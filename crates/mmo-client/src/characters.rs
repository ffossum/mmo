use bevy::prelude::*;
use lightyear::prelude::{Interpolated, Predicted, is_in_rollback};
use mmo_protocol::{
    CHARACTER_CYLINDER_LENGTH, CHARACTER_RADIUS, CharacterState, CombatVitals, PlayerAppearance,
    lerp_angle,
};
use mmo_sim::SimSet;

use crate::hud::DebugHudState;

const VISUAL_CORRECTION_DECAY_RATE: f32 = 14.0;
const VISUAL_SNAP_DISTANCE: f32 = 3.0;
const ROLLBACK_OFFSET_THRESHOLD: f32 = 0.04;

/// Tracks the smooth visual rig entity associated with a replicated simulation entity.
#[derive(Component, Debug)]
pub struct CharacterVisual {
    pub sim_entity: Entity,
    pub is_local: bool,
    pub prev_pos: Vec3,
    pub curr_pos: Vec3,
    pub prev_yaw: f32,
    pub curr_yaw: f32,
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

/// Spawns geometric capsule + facing-visor visuals for local `Predicted` and remote `Interpolated`
/// players, applying smooth frame interpolation and exponential visual rollback error decay.
pub struct CharacterVisualsPlugin;

impl Plugin for CharacterVisualsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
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
                .chain(),
        );
    }
}

type NewCharacterItem<'a> = (Entity, &'a CharacterState, Option<&'a PlayerAppearance>);
type NewPredictedFilter = (With<Predicted>, Without<HasVisualRig>);
type NewInterpolatedFilter = (With<Interpolated>, Without<HasVisualRig>);

fn spawn_missing_character_visuals(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    new_predicted: Query<NewCharacterItem<'_>, NewPredictedFilter>,
    new_interpolated: Query<NewCharacterItem<'_>, NewInterpolatedFilter>,
) {
    let mut spawn_rig = |sim_entity: Entity,
                         state: &CharacterState,
                         appearance: Option<&PlayerAppearance>,
                         is_local: bool| {
        let [r, g, b, a] = appearance
            .map(|ap| ap.color_rgba)
            .unwrap_or([0.25, 0.65, 0.95, 1.0]);

        let archetype = appearance
            .map(|ap| ap.archetype.as_str())
            .unwrap_or("player_capsule");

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
        // backpack for Players.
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

        let visual_root = commands
            .spawn((
                Name::new(if is_local {
                    "LocalCharacterVisual"
                } else {
                    "RemoteCharacterVisual"
                }),
                CharacterVisual {
                    sim_entity,
                    is_local,
                    prev_pos: state.position,
                    curr_pos: state.position,
                    prev_yaw: state.yaw,
                    curr_yaw: state.yaw,
                    visual_offset: Vec3::ZERO,
                    last_rendered_pos: state.position,
                },
                Mesh3d(body_mesh),
                MeshMaterial3d(body_mat),
                Transform::from_translation(state.position)
                    .with_rotation(Quat::from_rotation_y(state.yaw)),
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
            .id();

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
        let expected_step_limit = 0.6; // > max single-tick travel at 7 m/s (0.23m) + jump
        let step_delta = state.position - visual.curr_pos;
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
        } else {
            visual.prev_pos = visual.curr_pos;
        }

        visual.curr_pos = state.position;
        visual.prev_yaw = visual.curr_yaw;
        visual.curr_yaw = state.yaw;
    }
}

fn update_character_visuals(
    time: Res<Time>,
    fixed_time: Res<Time<Fixed>>,
    sim_states: Query<(&CharacterState, Option<&CombatVitals>)>,
    mut visuals: Query<(&mut CharacterVisual, &mut Transform)>,
) {
    let dt = time.delta_secs();
    let alpha = fixed_time.overstep_fraction();
    let decay = (-VISUAL_CORRECTION_DECAY_RATE * dt).exp();

    for (mut visual, mut transform) in &mut visuals {
        let Ok((state, vitals)) = sim_states.get(visual.sim_entity) else {
            continue;
        };
        let is_dead = vitals.is_some_and(|v| !v.alive);

        let (mut pos, yaw) = if visual.is_local {
            visual.visual_offset *= decay;
            if visual.visual_offset.length_squared() < 1e-6 {
                visual.visual_offset = Vec3::ZERO;
            }
            let interp_pos = visual.prev_pos.lerp(visual.curr_pos, alpha);
            let rendered_pos = interp_pos + visual.visual_offset;
            let interp_yaw = lerp_angle(visual.prev_yaw, visual.curr_yaw, alpha);
            visual.last_rendered_pos = rendered_pos;
            (rendered_pos, interp_yaw)
        } else {
            // Remote entities are already smoothly interpolated by `lightyear`'s InterpolationPlugin.
            visual.last_rendered_pos = state.position;
            (state.position, state.yaw)
        };

        let mut rot = Quat::from_rotation_y(yaw);
        if is_dead {
            // Lay collapsed on the ground when defeated.
            pos.y -= 0.52;
            rot *= Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        }

        transform.translation = pos;
        transform.rotation = rot;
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

fn cleanup_orphaned_visuals(
    mut commands: Commands,
    sim_entities: Query<(), With<CharacterState>>,
    visuals: Query<(Entity, &CharacterVisual)>,
    ghosts: Query<(Entity, &DebugGhostVisual)>,
) {
    for (visual_entity, visual) in &visuals {
        if sim_entities.get(visual.sim_entity).is_err() {
            commands.entity(visual_entity).despawn();
        }
    }
    for (ghost_entity, ghost) in &ghosts {
        if sim_entities.get(ghost.sim_entity).is_err() {
            commands.entity(ghost_entity).despawn();
        }
    }
}
