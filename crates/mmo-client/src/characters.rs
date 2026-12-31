use bevy::prelude::*;
use lightyear::prelude::{Interpolated, Predicted, is_in_rollback};
use mmo_protocol::{
    CHARACTER_CYLINDER_LENGTH, CHARACTER_RADIUS, CharacterState, CombatVitals, PlayerAppearance,
    TransportId, lerp_angle,
};
use mmo_sim::SimSet;

use crate::character_anim::{
    PendingPlayerRigSetup, PlayerAnimationPlugin, PlayerCharacterAssets,
    player_model_local_transform,
};
use crate::hud::DebugHudState;
use crate::transports::{RenderedTransportPoses, TransportVisualSet};
use crate::world::PlayerUnderRoof;

const VISUAL_CORRECTION_DECAY_RATE: f32 = 14.0;
const VISUAL_SNAP_DISTANCE: f32 = 3.0;
const ROLLBACK_OFFSET_THRESHOLD: f32 = 0.04;

/// Tracks the smooth visual rig entity associated with a replicated simulation entity.
#[derive(Component, Debug)]
pub struct CharacterVisual {
    pub sim_entity: Entity,
    pub is_local: bool,
    /// `true` for rigged `.glb` humanoid characters (death animated via `Death01` clip);
    /// `false` for geometric capsule NPCs (death tips the capsule onto the ground).
    pub uses_skeletal_rig: bool,
    pub prev_pos: Vec3,
    pub curr_pos: Vec3,
    pub prev_yaw: f32,
    pub curr_yaw: f32,
    pub prev_standing_on: Option<TransportId>,
    pub curr_standing_on: Option<TransportId>,
    pub prev_local_pos: Vec3,
    pub curr_local_pos: Vec3,
    pub prev_local_yaw: f32,
    pub curr_local_yaw: f32,
    pub visual_offset: Vec3,
    pub last_rendered_pos: Vec3,
}

/// Marker placed on a simulation entity once its 3D geometric visual rig has been spawned.
#[derive(Component, Debug)]
pub struct HasVisualRig(pub Entity);

/// Optional translucent ghost mesh showing the raw logical simulation state (toggled via `F4`).
#[derive(Component, Debug)]
pub struct DebugGhostVisual {
    pub sim_entity: Entity,
}

/// System set in `Update` where character visuals update their transforms (after transports,
/// before camera tracking and floating world-space HP bars).
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CharacterVisualSet;

/// Spawns geometric capsule + facing-visor visuals for local `Predicted` and remote `Interpolated`
/// players, applying smooth frame interpolation and exponential visual rollback error decay.
pub struct CharacterVisualsPlugin;

impl Plugin for CharacterVisualsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(PlayerAnimationPlugin)
            .add_systems(
                FixedUpdate,
                capture_predicted_visual_step
                    .in_set(SimSet::PostStep)
                    .run_if(not(is_in_rollback)),
            )
            .add_systems(
                Update,
                (
                    spawn_missing_character_visuals,
                    update_character_visuals,
                    update_debug_ghost_visuals,
                    cleanup_orphaned_visuals,
                )
                    .chain()
                    .in_set(CharacterVisualSet)
                    .after(TransportVisualSet),
            );
    }
}

type NewCharacterItem<'a> = (Entity, &'a CharacterState, Option<&'a PlayerAppearance>);
type NewPredictedFilter = (With<Predicted>, Without<HasVisualRig>);
type NewInterpolatedFilter = (With<Interpolated>, Without<HasVisualRig>);

fn spawn_missing_character_visuals(
    mut commands: Commands,
    player_assets: Option<Res<PlayerCharacterAssets>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    new_predicted: Query<NewCharacterItem<'_>, NewPredictedFilter>,
    new_interpolated: Query<NewCharacterItem<'_>, NewInterpolatedFilter>,
) {
    let mut spawn_rig = |sim_entity: Entity,
                         state: &CharacterState,
                         appearance: Option<&PlayerAppearance>,
                         is_local: bool| {
        let color_rgba = appearance
            .map(|ap| ap.color_rgba)
            .unwrap_or([0.25, 0.65, 0.95, 1.0]);
        let [r, g, b, a] = color_rgba;

        let archetype = appearance
            .map(|ap| ap.archetype.as_str())
            .unwrap_or("player_capsule");

        let is_playable_character = !matches!(archetype, "hostile_npc" | "training_dummy");
        let use_skeletal_rig = is_playable_character && player_assets.is_some();

        let visual_comp = CharacterVisual {
            sim_entity,
            is_local,
            uses_skeletal_rig: use_skeletal_rig,
            prev_pos: state.position,
            curr_pos: state.position,
            prev_yaw: state.yaw,
            curr_yaw: state.yaw,
            prev_standing_on: state.standing_on,
            curr_standing_on: state.standing_on,
            prev_local_pos: state.transport_local_pos,
            curr_local_pos: state.transport_local_pos,
            prev_local_yaw: state.transport_local_yaw,
            curr_local_yaw: state.transport_local_yaw,
            visual_offset: Vec3::ZERO,
            last_rendered_pos: state.position,
        };

        let root_transform = Transform::from_translation(state.position)
            .with_rotation(Quat::from_rotation_y(state.yaw));

        let visual_root = if let Some(ref assets) = player_assets
            && is_playable_character
        {
            commands
                .spawn((
                    Name::new(if is_local {
                        "LocalCharacterVisual"
                    } else {
                        "RemoteCharacterVisual"
                    }),
                    visual_comp,
                    root_transform,
                    Visibility::default(),
                ))
                .with_children(|parent| {
                    parent.spawn((
                        Name::new("PlayerCharacterModel"),
                        PendingPlayerRigSetup {
                            sim_entity,
                            color_rgba,
                        },
                        WorldAssetRoot(assets.scene.clone()),
                        player_model_local_transform(),
                    ));
                })
                .id()
        } else {
            let body_mesh = meshes.add(Capsule3d::new(CHARACTER_RADIUS, CHARACTER_CYLINDER_LENGTH));
            let body_mat = materials.add(StandardMaterial {
                base_color: Color::srgba(r, g, b, a),
                perceptual_roughness: 0.45,
                metallic: 0.08,
                ..default()
            });

            // Dark facing visor on the front (-Z) so character heading is immediately obvious.
            let visor_mesh = meshes.add(Cuboid::new(0.42, 0.16, 0.22));
            let visor_color = if archetype == "hostile_npc" {
                Color::srgb(0.95, 0.25, 0.12)
            } else {
                Color::srgb(0.10, 0.12, 0.16)
            };
            let visor_mat = materials.add(StandardMaterial {
                base_color: visor_color,
                perceptual_roughness: 0.25,
                metallic: 0.2,
                ..default()
            });

            // Distinct silhouette accents: crossbeam arms for Training Dummy, pauldrons for Hostile NPCs,
            // backpack for fallback capsule players.
            let accent_mesh = match archetype {
                "training_dummy" => meshes.add(Cuboid::new(1.5, 0.18, 0.18)),
                "hostile_npc" => meshes.add(Cuboid::new(1.05, 0.28, 0.34)),
                _ => meshes.add(Cuboid::new(0.46, 0.50, 0.18)),
            };
            let accent_transform = match archetype {
                "training_dummy" => Transform::from_xyz(0.0, 0.26, 0.0),
                "hostile_npc" => Transform::from_xyz(0.0, 0.32, 0.02),
                _ => Transform::from_xyz(0.0, 0.08, 0.36),
            };
            let accent_mat = materials.add(StandardMaterial {
                base_color: if archetype == "training_dummy" {
                    Color::srgb(0.48, 0.32, 0.18)
                } else {
                    Color::srgb(r * 0.55, g * 0.55, b * 0.55)
                },
                perceptual_roughness: 0.7,
                ..default()
            });

            commands
                .spawn((
                    Name::new(if is_local {
                        "LocalCharacterVisual"
                    } else {
                        "RemoteCharacterVisual"
                    }),
                    visual_comp,
                    Mesh3d(body_mesh),
                    MeshMaterial3d(body_mat),
                    root_transform,
                    Visibility::default(),
                ))
                .with_children(|parent| {
                    parent.spawn((
                        Mesh3d(visor_mesh),
                        MeshMaterial3d(visor_mat),
                        Transform::from_xyz(0.0, 0.42, -0.34),
                    ));
                    parent.spawn((
                        Mesh3d(accent_mesh),
                        MeshMaterial3d(accent_mat),
                        accent_transform,
                    ));
                })
                .id()
        };

        commands
            .entity(sim_entity)
            .insert(HasVisualRig(visual_root));

        if is_local {
            let ghost_mesh = meshes.add(Capsule3d::new(
                CHARACTER_RADIUS * 1.03,
                CHARACTER_CYLINDER_LENGTH,
            ));
            let ghost_mat = materials.add(StandardMaterial {
                base_color: Color::srgba(1.0, 0.9, 0.2, 0.35),
                alpha_mode: AlphaMode::Blend,
                unlit: true,
                ..default()
            });
            commands.spawn((
                Name::new("DebugGhostVisual"),
                DebugGhostVisual { sim_entity },
                Mesh3d(ghost_mesh),
                MeshMaterial3d(ghost_mat),
                Transform::from_translation(state.position)
                    .with_rotation(Quat::from_rotation_y(state.yaw)),
                Visibility::Hidden,
            ));
        }
    };

    for (entity, state, appearance) in &new_predicted {
        spawn_rig(entity, state, appearance, true);
    }
    for (entity, state, appearance) in &new_interpolated {
        spawn_rig(entity, state, appearance, false);
    }
}

/// Captures each non-rollback 30 Hz fixed tick for frame interpolation and smooth rollback decay.
fn capture_predicted_visual_step(
    sim_states: Query<&CharacterState, With<Predicted>>,
    mut visuals: Query<&mut CharacterVisual>,
) {
    for mut visual in &mut visuals {
        if !visual.is_local {
            continue;
        }
        let Ok(state) = sim_states.get(visual.sim_entity) else {
            continue;
        };

        // Detect discontinuous jump (e.g., lightyear rollback correction) by comparing the
        // previous tick's logical position against where the character actually stepped from.
        // When riding the same transport, compare in transport-local space so fast ship motion
        // never falsely trips the rollback smoothing threshold.
        let expected_step_limit = 0.6; // > max single-tick travel at 7 m/s (0.23m) + jump
        let same_transport =
            state.standing_on.is_some() && state.standing_on == visual.curr_standing_on;
        let step_delta = if same_transport {
            state.transport_local_pos - visual.curr_local_pos
        } else {
            state.position - visual.curr_pos
        };
        if step_delta.length() > expected_step_limit {
            let visual_err = visual.last_rendered_pos - state.position;
            if visual_err.length() <= VISUAL_SNAP_DISTANCE
                && visual_err.length() > ROLLBACK_OFFSET_THRESHOLD
            {
                visual.visual_offset = visual_err;
            } else {
                visual.visual_offset = Vec3::ZERO;
            }
            visual.prev_pos = state.position;
            visual.prev_local_pos = state.transport_local_pos;
        } else {
            visual.prev_pos = visual.curr_pos;
            visual.prev_local_pos = visual.curr_local_pos;
        }

        visual.curr_pos = state.position;
        visual.prev_yaw = visual.curr_yaw;
        visual.curr_yaw = state.yaw;
        visual.prev_standing_on = visual.curr_standing_on;
        visual.curr_standing_on = state.standing_on;
        visual.curr_local_pos = state.transport_local_pos;
        visual.prev_local_yaw = visual.curr_local_yaw;
        visual.curr_local_yaw = state.transport_local_yaw;
    }
}

fn update_character_visuals(
    time: Res<Time>,
    fixed_time: Res<Time<Fixed>>,
    rendered_transports: Option<Res<RenderedTransportPoses>>,
    under_roof: Option<Res<PlayerUnderRoof>>,
    sim_states: Query<(&CharacterState, Option<&CombatVitals>)>,
    mut visuals: Query<(&mut CharacterVisual, &mut Transform, &mut Visibility)>,
) {
    let dt = time.delta_secs();
    let alpha = fixed_time.overstep_fraction();
    let decay = (-VISUAL_CORRECTION_DECAY_RATE * dt).exp();

    for (mut visual, mut transform, mut visibility) in &mut visuals {
        let Ok((state, vitals)) = sim_states.get(visual.sim_entity) else {
            continue;
        };
        let is_dead = vitals.is_some_and(|v| !v.alive);

        let (mut pos, yaw) = if visual.is_local {
            visual.visual_offset *= decay;
            if visual.visual_offset.length_squared() < 1e-6 {
                visual.visual_offset = Vec3::ZERO;
            }
            let (interp_pos, interp_yaw) = if let Some(tid) = visual.curr_standing_on
                && visual.prev_standing_on == Some(tid)
                && let Some(tpose) = rendered_transports.as_deref().and_then(|rt| rt.0.get(&tid))
            {
                let local_pos = visual.prev_local_pos.lerp(visual.curr_local_pos, alpha);
                let local_yaw = lerp_angle(visual.prev_local_yaw, visual.curr_local_yaw, alpha);
                (
                    tpose.transform_point(local_pos),
                    (tpose.yaw + local_yaw).rem_euclid(std::f32::consts::TAU),
                )
            } else {
                (
                    visual.prev_pos.lerp(visual.curr_pos, alpha),
                    lerp_angle(visual.prev_yaw, visual.curr_yaw, alpha),
                )
            };
            let rendered_pos = interp_pos + visual.visual_offset;
            visual.last_rendered_pos = rendered_pos;
            (rendered_pos, interp_yaw)
        } else {
            // Remote entities on moving transports anchor to the transport's current sub-frame
            // deck pose using their interpolated transport-local coords (zero deck sliding under RTT).
            let (resolved_pos, resolved_yaw) = rendered_transports
                .as_deref()
                .map_or((state.position, state.yaw), |rt| {
                    rt.resolve_character_pose(state)
                });
            visual.last_rendered_pos = resolved_pos;
            (resolved_pos, resolved_yaw)
        };

        let mut rot = Quat::from_rotation_y(yaw);
        if is_dead && !visual.uses_skeletal_rig {
            // Lay geometric NPC capsules collapsed on the ground when defeated
            // (rigged characters play their `Death01` skeletal animation instead).
            pos.y -= 0.52;
            rot *= Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        }

        transform.translation = pos;
        transform.rotation = rot;

        let target_vis = if !visual.is_local
            && under_roof
                .as_deref()
                .is_some_and(|roof| roof.is_entity_hidden(visual.sim_entity))
        {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if *visibility != target_vis {
            *visibility = target_vis;
        }
    }
}

fn update_debug_ghost_visuals(
    hud: Res<DebugHudState>,
    sim_states: Query<&CharacterState>,
    mut ghosts: Query<(&DebugGhostVisual, &mut Transform, &mut Visibility)>,
) {
    for (ghost, mut transform, mut visibility) in &mut ghosts {
        if !hud.show_ghost {
            *visibility = Visibility::Hidden;
            continue;
        }
        if let Ok(state) = sim_states.get(ghost.sim_entity) {
            *visibility = Visibility::Visible;
            transform.translation = state.position;
            transform.rotation = Quat::from_rotation_y(state.yaw);
        }
    }
}

type LiveSimEntityFilter = Or<(With<Predicted>, With<Interpolated>)>;

/// Despawns visual rigs only when their owning `Predicted`/`Interpolated` entity is gone,
/// never on transient `CharacterState` removals from `lightyear_interpolation`'s history buffer.
/// Also clears any stale `HasVisualRig` whose target visual no longer exists.
fn cleanup_orphaned_visuals(
    mut commands: Commands,
    live_sim_entities: Query<(), LiveSimEntityFilter>,
    rigs_on_sim: Query<(Entity, &HasVisualRig)>,
    visuals: Query<(Entity, &CharacterVisual)>,
    ghosts: Query<(Entity, &DebugGhostVisual)>,
) {
    for (visual_entity, visual) in &visuals {
        if live_sim_entities.get(visual.sim_entity).is_err() {
            commands.entity(visual_entity).despawn();
        }
    }
    for (ghost_entity, ghost) in &ghosts {
        if live_sim_entities.get(ghost.sim_entity).is_err() {
            commands.entity(ghost_entity).despawn();
        }
    }
    for (sim_entity, rig) in &rigs_on_sim {
        if visuals.get(rig.0).is_err() {
            commands.entity(sim_entity).remove::<HasVisualRig>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::IncomingCombatEvent;
    use bevy::animation::AnimationPlugin;
    use bevy::gltf::GltfPlugin;
    use bevy::image::ImagePlugin;
    use bevy::mesh::MeshPlugin;
    use bevy::world_serialization::WorldSerializationPlugin;

    fn build_visuals_test_app() -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin {
                file_path: mmo_sim::resolve_assets_dir().to_string_lossy().into_owned(),
                ..default()
            },
            WorldSerializationPlugin,
            MeshPlugin,
            ImagePlugin::default(),
            GltfPlugin::default(),
            AnimationPlugin,
        ))
        .init_asset::<StandardMaterial>()
        .init_resource::<DebugHudState>()
        .add_message::<IncomingCombatEvent>()
        .add_plugins(CharacterVisualsPlugin);
        app.finish();
        app.cleanup();
        app
    }

    #[test]
    fn interpolated_visual_survives_transient_character_state_removal_and_cleans_up_on_despawn() {
        let mut app = build_visuals_test_app();
        app.update();

        let initial_pos = Vec3::new(4.0, 0.92, -6.0);
        let npc_entity = app
            .world_mut()
            .spawn((
                Interpolated,
                CharacterState {
                    position: initial_pos,
                    grounded: true,
                    ..Default::default()
                },
                PlayerAppearance {
                    display_name: "Training Dummy".to_string(),
                    archetype: "training_dummy".to_string(),
                    color_rgba: [0.85, 0.72, 0.42, 1.0],
                },
            ))
            .id();

        app.update();
        let visual_entity = app
            .world()
            .get::<HasVisualRig>(npc_entity)
            .expect("NPC visual rig must spawn")
            .0;
        assert!(app.world().get::<CharacterVisual>(visual_entity).is_some());

        // Simulate `lightyear_interpolation` temporarily removing `CharacterState` when the
        // interpolation timeline steps behind the oldest retained history keyframe.
        app.world_mut()
            .entity_mut(npc_entity)
            .remove::<CharacterState>();
        app.update();
        app.update();

        assert!(
            app.world().get::<CharacterVisual>(visual_entity).is_some(),
            "NPC visual must NOT be despawned on transient CharacterState removal"
        );

        // Once `lightyear` re-inserts `CharacterState`, the existing visual tracks updates cleanly.
        let moved_pos = Vec3::new(5.5, 0.92, -6.0);
        app.world_mut()
            .entity_mut(npc_entity)
            .insert(CharacterState {
                position: moved_pos,
                grounded: true,
                ..Default::default()
            });
        app.update();
        let tf = app
            .world()
            .get::<Transform>(visual_entity)
            .expect("visual transform still exists");
        assert_eq!(tf.translation, moved_pos);

        // Actually despawning the replicated entity cleans up its visual rig.
        app.world_mut().entity_mut(npc_entity).despawn();
        app.update();
        assert!(
            app.world().get_entity(visual_entity).is_err(),
            "visual rig must despawn when its owning entity despawns"
        );
    }

    #[test]
    fn stale_has_visual_rig_self_heals_if_visual_is_missing() {
        let mut app = build_visuals_test_app();
        app.update();

        let npc_entity = app
            .world_mut()
            .spawn((
                Interpolated,
                CharacterState::standing_at(2.0, 0.0, -3.0, 0.0),
                PlayerAppearance {
                    display_name: "Hostile Mob".to_string(),
                    archetype: "hostile_npc".to_string(),
                    color_rgba: [0.85, 0.25, 0.20, 1.0],
                },
            ))
            .id();

        app.update();
        let first_visual = app.world().get::<HasVisualRig>(npc_entity).unwrap().0;

        // Simulate visual entity unexpectedly disappearing while HasVisualRig remains.
        app.world_mut().entity_mut(first_visual).despawn();
        app.update(); // cleanup removes stale HasVisualRig
        app.update(); // spawn_missing_character_visuals respawns fresh rig

        let healed_visual = app
            .world()
            .get::<HasVisualRig>(npc_entity)
            .expect("missing rig must self-heal")
            .0;
        assert_ne!(healed_visual, first_visual);
        assert!(app.world().get::<CharacterVisual>(healed_visual).is_some());
    }
}
