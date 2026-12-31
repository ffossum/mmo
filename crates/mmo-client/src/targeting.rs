use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use mmo_protocol::{
    ABILITY_COUNT, AbilityId, AimData, CHARACTER_HALF_HEIGHT, CastState, CharacterState,
    CombatVitals, EntityId, NetEntityId, UnitFaction, UpdateCastAimRequest, UseAbilityRequest,
};
use mmo_sim::{
    PROJECTILE_MUZZLE_OFFSET_Y, SpatialQuery, UnitHitbox, clamp_ground_aim_point, forward_from_yaw,
    raycast_crosshair_aim, world_solid_filter, yaw_toward,
};

use crate::camera::{CameraControlSet, OrbitCamera};
use crate::net::{ClientCombatOutbox, CombatInputSet, LocalPlayerEntity};
use crate::transports::{RenderedTransportPoses, TransportVisualSet};
use crate::world::PlayerUnderRoof;

const CURSOR_RAY_MAX_DIST: f32 = 80.0;
const ATTACK_FACE_LINGER_SECS: f32 = 0.35;

/// Live 3D free-cursor aim solution updated every frame by raycasting from the mouse cursor.
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct CrosshairAimState {
    /// Latest sanitized `AimData` pointing from the character toward the mouse cursor.
    pub aim: AimData,
    /// Exact 3D world point under the cursor.
    pub aim_point: Vec3,
    /// Ground point clamped to AoE range (`24 m`) for the live ground-aim ring preview.
    pub clamped_ground_point: Vec3,
    /// True when the cursor is inside the window and producing a valid world ray.
    pub has_cursor_aim: bool,
    /// Alive unit currently hovered by the mouse cursor (visual inspection only — no lock-on).
    pub hovered_unit: Option<EntityId>,
    /// Brief facing-linger timer after firing an instant skill out of combat so opening swings/shots
    /// immediately face the cursor even before `in_combat` activates.
    pub attack_face_linger_secs: f32,
}

/// Free-cursor 3D aiming & action-combat input plugin (`LMB` Cleave, `1`–`5` cursor-aimed
/// skillshots, live aim steering while casting, `Esc` cancels cast).
pub struct TargetingAndCombatInputPlugin;

impl Plugin for TargetingAndCombatInputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CrosshairAimState>().add_systems(
            Update,
            (update_cursor_aim, handle_action_combat_inputs)
                .chain()
                .after(CameraControlSet)
                .after(TransportVisualSet)
                .in_set(CombatInputSet),
        );
    }
}

type UnitHitboxQueryItem<'a> = (
    &'a NetEntityId,
    &'a CharacterState,
    &'a UnitFaction,
    &'a CombatVitals,
);

#[allow(clippy::too_many_arguments)]
fn update_cursor_aim(
    time: Res<Time>,
    spatial_query: SpatialQuery,
    local_player: Res<LocalPlayerEntity>,
    under_roof: Res<PlayerUnderRoof>,
    rendered_transports: Option<Res<RenderedTransportPoses>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform, &OrbitCamera)>,
    units: Query<UnitHitboxQueryItem<'_>>,
    mut aim_state: ResMut<CrosshairAimState>,
) {
    aim_state.attack_face_linger_secs =
        (aim_state.attack_face_linger_secs - time.delta_secs()).max(0.0);

    let Ok((camera, cam_tf, orbit_cam)) = cameras.single() else {
        return;
    };
    let resolve_pos = |st: &CharacterState| {
        rendered_transports
            .as_deref()
            .map_or(st.position, |rt| rt.resolve_character_pose(st).0)
    };
    let (local_id, player_pos) = local_player
        .0
        .and_then(|e| units.get(e).ok())
        .map(|(id, st, _, _)| (Some(id.0), resolve_pos(st)))
        .unwrap_or((None, Vec3::ZERO));

    // While holding RMB (cursor hidden/locked), aim straight ahead along the camera direction
    // so character facing and any attacks fired while holding RMB stay aligned.
    if orbit_cam.rmb_orbiting {
        let forward = forward_from_yaw(orbit_cam.camera_yaw);
        let ahead_point = player_pos + forward * 12.0;
        aim_state.hovered_unit = None;
        aim_state.aim_point = ahead_point;
        aim_state.clamped_ground_point = ahead_point;
        aim_state.aim = AimData {
            yaw: orbit_cam.camera_yaw,
            direction: forward,
            ground_point: ahead_point,
        }
        .sanitized(player_pos);
        return;
    }

    let Ok(window) = windows.single() else {
        return;
    };
    let Some(cursor_pos) = window.cursor_position() else {
        aim_state.has_cursor_aim = false;
        aim_state.hovered_unit = None;
        return;
    };
    let Ok(ray) = camera.viewport_to_world(cam_tf, cursor_pos) else {
        aim_state.has_cursor_aim = false;
        return;
    };

    let hitboxes: Vec<UnitHitbox> = units
        .iter()
        .map(|(id, st, faction, vitals)| UnitHitbox {
            entity_id: id.0,
            position: resolve_pos(st),
            faction: faction.0,
            alive: vitals.alive,
        })
        .collect();

    // When the player is inside a cave, multi-story building, or under a ship's upper canopy
    // (under a hidden roof), pierce through overhead roof shells, upper stories, downward-facing
    // ceilings, and hollow wall backfaces above player head height so cursor aiming lands cleanly
    // on the floor/deck at player level.
    let indoor_cutaway_y = under_roof
        .active_cutaway_y
        .or(under_roof.ceiling_y)
        .map(|ceiling_y| (player_pos.y + 1.1).min(ceiling_y - 0.15));

    let world_filter = world_solid_filter();
    let hit = raycast_crosshair_aim(
        ray.origin,
        ray.direction,
        CURSOR_RAY_MAX_DIST,
        indoor_cutaway_y,
        local_id,
        &hitboxes,
        &spatial_query,
        &world_filter,
    );

    let clamped_ground = clamp_ground_aim_point(
        player_pos,
        hit.ground_point,
        AbilityId::ArcaneNova.spec().range,
        &spatial_query,
        &world_filter,
    );

    let muzzle = player_pos + Vec3::Y * PROJECTILE_MUZZLE_OFFSET_Y;

    // When aiming at a hovered unit, aim directly at its chest. When aiming at walkable ground,
    // elevate the projectile target to chest height above the terrain so skillshots glide cleanly
    // across flat plazas and hills. When aiming at a vertical wall, stay at chest height above the
    // clamped floor instead of shooting upward into the ceiling/sky.
    let projectile_target = if let Some(hovered_id) = hit.hovered_unit
        && let Some(hovered_hb) = hitboxes.iter().find(|h| h.entity_id == hovered_id)
    {
        hovered_hb.position + Vec3::Y * PROJECTILE_MUZZLE_OFFSET_Y
    } else if hit.hit_normal.y >= 0.45 {
        hit.ground_point + Vec3::Y * (CHARACTER_HALF_HEIGHT + PROJECTILE_MUZZLE_OFFSET_Y)
    } else {
        Vec3::new(
            hit.aim_point.x,
            clamped_ground.y + CHARACTER_HALF_HEIGHT + PROJECTILE_MUZZLE_OFFSET_Y,
            hit.aim_point.z,
        )
    };

    let raw_dir = projectile_target - muzzle;
    let aim_yaw = yaw_toward(player_pos, hit.aim_point).unwrap_or(orbit_cam.character_yaw);
    let direction = if raw_dir.length_squared() > 1e-4 {
        raw_dir.normalize()
    } else {
        Quat::from_rotation_y(aim_yaw) * Vec3::NEG_Z
    };

    aim_state.has_cursor_aim = true;
    aim_state.aim_point = hit.aim_point;
    aim_state.clamped_ground_point = clamped_ground;
    aim_state.hovered_unit = hit.hovered_unit;
    aim_state.aim = AimData {
        yaw: aim_yaw,
        direction,
        ground_point: clamped_ground,
    }
    .sanitized(player_pos);
}

#[allow(clippy::too_many_arguments)]
fn handle_action_combat_inputs(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    local_player: Res<LocalPlayerEntity>,
    local_casts: Query<&CastState>,
    mut aim_state: ResMut<CrosshairAimState>,
    mut outbox: ResMut<ClientCombatOutbox>,
) {
    let is_casting = local_player
        .0
        .and_then(|e| local_casts.get(e).ok())
        .is_some_and(|c| c.0.is_some());

    // Stream updated cursor aim while casting so players can track moving mobs or adjust Heal Ring.
    if is_casting && aim_state.has_cursor_aim {
        outbox.cast_aim_update = Some(UpdateCastAimRequest { aim: aim_state.aim });
    }

    // Escape cancels any active spell cast.
    if keys.just_pressed(KeyCode::Escape) && is_casting {
        outbox.cancel_cast = true;
    }

    // LMB triggers instant melee Cleave aimed directly toward the cursor.
    if mouse_buttons.just_pressed(MouseButton::Left) {
        aim_state.attack_face_linger_secs = ATTACK_FACE_LINGER_SECS;
        outbox.ability_requests.push(UseAbilityRequest {
            ability: AbilityId::Strike,
            aim: aim_state.aim,
        });
    }

    // Action bar hotkeys 1..=5 fire cursor-aimed skillshots.
    const HOTKEYS: [(KeyCode, AbilityId); ABILITY_COUNT] = [
        (KeyCode::Digit1, AbilityId::Strike),
        (KeyCode::Digit2, AbilityId::Fireball),
        (KeyCode::Digit3, AbilityId::Smite),
        (KeyCode::Digit4, AbilityId::LesserHeal),
        (KeyCode::Digit5, AbilityId::ArcaneNova),
    ];

    for (key, ability) in HOTKEYS {
        if keys.just_pressed(key) {
            aim_state.attack_face_linger_secs = ATTACK_FACE_LINGER_SECS;
            outbox.ability_requests.push(UseAbilityRequest {
                ability,
                aim: aim_state.aim,
            });
        }
    }
}
