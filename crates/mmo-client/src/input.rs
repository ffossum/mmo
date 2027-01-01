use bevy::prelude::*;
use lightyear::prelude::client::input::InputSystems;
use mmo_protocol::{CastState, CharacterState, CombatVitals, InputCommand, TransportId};
use mmo_sim::{ActiveTransports, SimPreSet, forward_from_yaw, yaw_toward};

use crate::camera::{CameraControlSet, OrbitCamera};
use crate::net::{DesiredInput, LocalPlayerEntity};
use crate::targeting::CrosshairAimState;

/// Latches edge-triggered jump presses from variable-FPS `Update` frames so quick Space taps
/// are never lost between 30 Hz `FixedPreUpdate` ticks.
#[derive(Resource, Debug, Default)]
struct JumpLatch(bool);

/// Tracks the local player's locked heading relative to a carrying moving transport while idle
/// out-of-combat so the character rotates smoothly and drift-free with a turning ship.
#[derive(Resource, Debug, Default, Clone, Copy)]
struct TransportFacingLock {
    deck_lock: Option<(TransportId, f32)>,
}

/// Captures camera-relative WASD + Space inputs with combat-aware cursor facing and rotating
/// transport carry:
/// - In combat, casting, or briefly after firing an opening attack -> continuously face the
///   mouse cursor (`aim.yaw`) while moving camera-relative (100% speed normally, 65% while casting).
/// - Out of combat -> WASD automatically turns the character in the direction they're running;
///   standing idle on a rotating transport keeps the character's facing locked to the deck.
pub struct PlayerInputPlugin;

impl Plugin for PlayerInputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<JumpLatch>()
            .init_resource::<TransportFacingLock>()
            .add_systems(Update, sample_keyboard_and_facing.after(CameraControlSet))
            .add_systems(
                FixedPreUpdate,
                (
                    sync_transport_facing_lock_for_tick
                        .after(SimPreSet::UpdateTransports)
                        .before(InputSystems::WriteClientInputs),
                    consume_jump_latch.after(InputSystems::WriteClientInputs),
                ),
            );
    }
}

/// Pure inputs to `compute_character_input` for deterministic, testable facing & movement math.
#[derive(Debug, Clone, Copy)]
pub struct CharacterInputContext {
    pub cam_forward_axis: f32,
    pub cam_right_axis: f32,
    pub camera_yaw: f32,
    pub prev_character_yaw: f32,
    /// When `Some(yaw)` (in combat, casting, or opening swing), face cursor while moving
    /// camera-relative; when `None` (out of combat), turn into the movement direction.
    pub cursor_face_yaw: Option<f32>,
    pub jump: bool,
}

/// Resolves whether character facing is locked to a specific yaw (`Some(yaw)`) or driven by
/// movement (`None` -> face run direction when moving, stay still when idle).
#[must_use]
pub fn resolve_face_yaw(
    rmb_orbiting: bool,
    wants_combat_facing: bool,
    camera_yaw: f32,
    cursor_aim_yaw: Option<f32>,
    prev_character_yaw: f32,
) -> Option<f32> {
    if !wants_combat_facing {
        return None;
    }
    if rmb_orbiting {
        Some(camera_yaw)
    } else {
        Some(cursor_aim_yaw.unwrap_or(prev_character_yaw))
    }
}

/// Minimum facing delta (radians, ~0.057 deg) required before updating `InputCommand::yaw`.
///
/// Prevents sub-pixel cursor raycast float jitter from breaking `lightyear`'s `SameAsPrecedent`
/// run-length compression across redundant UDP input packets while standing still or riding
/// moving transports.
const YAW_CHANGE_EPSILON_RAD: f32 = 1e-3;

fn shortest_angle_delta(a: f32, b: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let mut d = (a - b).rem_euclid(tau);
    if d > std::f32::consts::PI {
        d -= tau;
    }
    d.abs()
}

fn stabilize_yaw(candidate_yaw: f32, prev_yaw: f32) -> f32 {
    let normalized = candidate_yaw.rem_euclid(std::f32::consts::TAU);
    let prev_normalized = prev_yaw.rem_euclid(std::f32::consts::TAU);
    if shortest_angle_delta(normalized, prev_normalized) < YAW_CHANGE_EPSILON_RAD {
        prev_normalized
    } else {
        normalized
    }
}

/// Resolves an idle character's world yaw while standing on a rotating transport, returning
/// `(effective_prev_yaw, next_deck_lock)`.
///
/// While idle out-of-combat on a transport (`!overridden_by_player`), locks the character's yaw
/// relative to the deck so `world_yaw = transport_yaw + local_yaw` turns cleanly with the ship
/// with zero cumulative float drift. Movement, combat/cast cursor aiming, or disembarking clears
/// the lock cleanly.
#[must_use]
pub fn resolve_transport_facing_lock(
    deck_lock: Option<(TransportId, f32)>,
    standing_on: Option<(TransportId, f32)>,
    prev_character_yaw: f32,
    overridden_by_player: bool,
) -> (f32, Option<(TransportId, f32)>) {
    if overridden_by_player {
        return (prev_character_yaw, None);
    }
    let Some((tid, transport_yaw)) = standing_on else {
        return (prev_character_yaw, None);
    };
    let local_yaw = match deck_lock {
        Some((locked_tid, locked_local)) if locked_tid == tid => locked_local,
        _ => (prev_character_yaw - transport_yaw).rem_euclid(std::f32::consts::TAU),
    };
    let world_yaw = (transport_yaw + local_yaw).rem_euclid(std::f32::consts::TAU);
    (world_yaw, Some((tid, local_yaw)))
}

/// Pure camera-relative movement & combat-aware facing calculation.
#[must_use]
pub fn compute_character_input(ctx: CharacterInputContext) -> InputCommand {
    let cam_rot = Quat::from_rotation_y(ctx.camera_yaw);
    let cam_forward = cam_rot * Vec3::NEG_Z;
    let cam_right = cam_rot * Vec3::X;

    let mut wish_world = cam_forward * ctx.cam_forward_axis + cam_right * ctx.cam_right_axis;
    let wish_len = wish_world.length();
    if wish_len > 1.0 {
        wish_world /= wish_len;
    }

    if let Some(raw_face_yaw) = ctx.cursor_face_yaw {
        let face_yaw = stabilize_yaw(raw_face_yaw, ctx.prev_character_yaw);
        let char_forward = forward_from_yaw(face_yaw);
        let char_right = Quat::from_rotation_y(face_yaw) * Vec3::X;
        return InputCommand {
            move_forward: wish_world.dot(char_forward),
            move_right: wish_world.dot(char_right),
            yaw: face_yaw,
            jump: ctx.jump,
        }
        .sanitized();
    }

    // Out of combat: turn into the camera-relative movement direction.
    if wish_world.length_squared() > 1e-6 {
        let raw_run_yaw = yaw_toward(Vec3::ZERO, wish_world).unwrap_or(ctx.prev_character_yaw);
        let run_yaw = stabilize_yaw(raw_run_yaw, ctx.prev_character_yaw);
        InputCommand {
            move_forward: wish_world.length().min(1.0),
            move_right: 0.0,
            yaw: run_yaw,
            jump: ctx.jump,
        }
        .sanitized()
    } else {
        InputCommand {
            move_forward: 0.0,
            move_right: 0.0,
            yaw: ctx.prev_character_yaw,
            jump: ctx.jump,
        }
        .sanitized()
    }
}

type LocalPlayerInputItem<'a> = (
    &'a CharacterState,
    Option<&'a CombatVitals>,
    Option<&'a CastState>,
);

#[allow(clippy::too_many_arguments)]
fn sample_keyboard_and_facing(
    keys: Res<ButtonInput<KeyCode>>,
    mut jump_latch: ResMut<JumpLatch>,
    mut facing_lock: ResMut<TransportFacingLock>,
    active_transports: Option<Res<ActiveTransports>>,
    local_player: Res<LocalPlayerEntity>,
    aim_state: Res<CrosshairAimState>,
    local_query: Query<LocalPlayerInputItem<'_>>,
    mut cameras: Query<&mut OrbitCamera>,
    mut desired: ResMut<DesiredInput>,
) {
    let mut forward = 0.0_f32;
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) {
        forward += 1.0;
    }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) {
        forward -= 1.0;
    }

    let mut right = 0.0_f32;
    if keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight) {
        right += 1.0;
    }
    if keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft) {
        right -= 1.0;
    }

    if keys.just_pressed(KeyCode::Space) {
        jump_latch.0 = true;
    }

    let Ok(mut cam) = cameras.single_mut() else {
        return;
    };

    let (standing_on_id, player_alive, in_combat, is_casting) = local_player
        .0
        .and_then(|e| local_query.get(e).ok())
        .map(|(state, vitals, cast)| {
            (
                state.standing_on,
                vitals.is_none_or(|v| v.alive),
                vitals.is_some_and(|v| v.in_combat),
                cast.is_some_and(|c| c.0.is_some()),
            )
        })
        .unwrap_or((None, true, false, false));

    let standing_on = standing_on_id.and_then(|tid| {
        active_transports
            .as_deref()
            .and_then(|t| t.curr_pose(tid))
            .map(|pose| (tid, pose.yaw))
    });

    if !player_alive {
        let (locked_yaw, next_lock) = resolve_transport_facing_lock(
            facing_lock.deck_lock,
            standing_on,
            cam.character_yaw,
            false,
        );
        facing_lock.deck_lock = next_lock;
        cam.character_yaw = locked_yaw;
        desired.0 = InputCommand {
            yaw: locked_yaw,
            ..Default::default()
        };
        return;
    }

    let wants_combat_facing = in_combat || is_casting || aim_state.attack_face_linger_secs > 0.0;
    let cursor_aim_yaw = aim_state.has_cursor_aim.then_some(aim_state.aim.yaw);
    let cursor_face_yaw = resolve_face_yaw(
        cam.rmb_orbiting,
        wants_combat_facing,
        cam.camera_yaw,
        cursor_aim_yaw,
        cam.character_yaw,
    );

    let has_move_input = forward != 0.0 || right != 0.0;
    let overridden_by_player = cursor_face_yaw.is_some() || has_move_input;
    let (effective_prev_yaw, next_lock) = resolve_transport_facing_lock(
        facing_lock.deck_lock,
        standing_on,
        cam.character_yaw,
        overridden_by_player,
    );
    facing_lock.deck_lock = next_lock;

    let cmd = compute_character_input(CharacterInputContext {
        cam_forward_axis: forward,
        cam_right_axis: right,
        camera_yaw: cam.camera_yaw,
        prev_character_yaw: effective_prev_yaw,
        cursor_face_yaw,
        jump: jump_latch.0 || keys.pressed(KeyCode::Space),
    });
    cam.character_yaw = cmd.yaw;
    desired.0 = cmd;
}

/// Refreshes `DesiredInput::yaw` on the exact `FixedPreUpdate` tick after `update_transport_colliders`
/// advances a turning transport's pose, keeping `transport_local_yaw` rock-solid constant with zero
/// 1-tick phase lag during ship rotation.
fn sync_transport_facing_lock_for_tick(
    facing_lock: Res<TransportFacingLock>,
    active_transports: Option<Res<ActiveTransports>>,
    mut cameras: Query<&mut OrbitCamera>,
    mut desired: ResMut<DesiredInput>,
) {
    let Some((tid, local_yaw)) = facing_lock.deck_lock else {
        return;
    };
    let Some(curr_pose) = active_transports.as_deref().and_then(|t| t.curr_pose(tid)) else {
        return;
    };
    let exact_world_yaw = (curr_pose.yaw + local_yaw).rem_euclid(std::f32::consts::TAU);
    desired.0.yaw = exact_world_yaw;
    if let Ok(mut cam) = cameras.single_mut() {
        cam.character_yaw = exact_world_yaw;
    }
}

fn consume_jump_latch(mut jump_latch: ResMut<JumpLatch>) {
    jump_latch.0 = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn angle_diff(a: f32, b: f32) -> f32 {
        let tau = std::f32::consts::TAU;
        let mut d = (a - b).rem_euclid(tau);
        if d > std::f32::consts::PI {
            d -= tau;
        }
        d.abs()
    }

    #[test]
    fn out_of_combat_movement_faces_run_direction() {
        // Camera looking -Z (yaw = 0); pressing S turns character toward +Z (yaw = PI).
        let cmd_s = compute_character_input(CharacterInputContext {
            cam_forward_axis: -1.0,
            cam_right_axis: 0.0,
            camera_yaw: 0.0,
            prev_character_yaw: 0.0,
            cursor_face_yaw: None,
            jump: false,
        });
        assert!(angle_diff(cmd_s.yaw, std::f32::consts::PI) < 1e-4);
        assert!((cmd_s.move_forward - 1.0).abs() < 1e-5);
        assert!(cmd_s.move_right.abs() < 1e-5);
    }

    #[test]
    fn in_combat_or_casting_faces_cursor_while_moving_camera_relative() {
        // Cursor is east (+X -> yaw = 3*PI/2). Camera looks north (-Z -> yaw = 0).
        let cursor_east_yaw = yaw_toward(Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)).unwrap();

        // Pressing W moves north (-Z) -> left (-X_local) of an east-facing character.
        let cmd_w = compute_character_input(CharacterInputContext {
            cam_forward_axis: 1.0,
            cam_right_axis: 0.0,
            camera_yaw: 0.0,
            prev_character_yaw: 0.0,
            cursor_face_yaw: Some(cursor_east_yaw),
            jump: false,
        });
        assert!(angle_diff(cmd_w.yaw, cursor_east_yaw) < 1e-4);
        assert!(cmd_w.move_forward.abs() < 1e-4);
        assert!((cmd_w.move_right + 1.0).abs() < 1e-4);
    }

    #[test]
    fn rmb_faces_camera_only_in_combat_or_casting_and_leaves_ooc_free() {
        let cam_yaw = 1.4;
        let cursor_yaw = Some(2.5);

        // Holding RMB while in combat or casting -> face camera.
        assert_eq!(
            resolve_face_yaw(true, true, cam_yaw, cursor_yaw, 0.0),
            Some(cam_yaw)
        );
        // Holding RMB out of combat (moving or standing still) -> None (face movement or stay still).
        assert_eq!(
            resolve_face_yaw(true, false, cam_yaw, cursor_yaw, 0.0),
            None
        );
        // Not holding RMB while in combat/casting -> face cursor.
        assert_eq!(
            resolve_face_yaw(false, true, cam_yaw, cursor_yaw, 0.0),
            cursor_yaw
        );
        // Out of combat standing still preserves previous facing cleanly.
        let idle = compute_character_input(CharacterInputContext {
            cam_forward_axis: 0.0,
            cam_right_axis: 0.0,
            camera_yaw: cam_yaw,
            prev_character_yaw: 0.75,
            cursor_face_yaw: None,
            jump: false,
        });
        assert!(angle_diff(idle.yaw, 0.75) < 1e-4);
    }

    #[test]
    fn yaw_hysteresis_suppresses_sub_milliradian_jitter_but_tracks_real_turns() {
        let prev_yaw = 4.462_687_5_f32;
        let jittered = compute_character_input(CharacterInputContext {
            cam_forward_axis: 0.0,
            cam_right_axis: 0.0,
            camera_yaw: 0.0,
            prev_character_yaw: prev_yaw,
            cursor_face_yaw: Some(4.462_685),
            jump: false,
        });
        assert_eq!(jittered.yaw, prev_yaw);

        let turned_yaw = prev_yaw + 0.05;
        let turned = compute_character_input(CharacterInputContext {
            cam_forward_axis: 0.0,
            cam_right_axis: 0.0,
            camera_yaw: 0.0,
            prev_character_yaw: prev_yaw,
            cursor_face_yaw: Some(turned_yaw),
            jump: false,
        });
        assert!(angle_diff(turned.yaw, turned_yaw) < 1e-6);
    }

    #[test]
    fn idle_character_rotates_with_ship_and_yields_to_movement_or_disembark() {
        let ship = TransportId::new(2);

        // Board ship (ship yaw = 0.0) facing 0.5 rad relative to deck, standing idle.
        let (yaw0, lock0) = resolve_transport_facing_lock(None, Some((ship, 0.0)), 0.5, false);
        assert!(angle_diff(yaw0, 0.5) < 1e-5);
        assert_eq!(lock0, Some((ship, 0.5)));

        // Ship turns by +1.2 rad (~69 deg) -> character rotates identically with the deck!
        let (yaw1, lock1) = resolve_transport_facing_lock(lock0, Some((ship, 1.2)), yaw0, false);
        assert!(angle_diff(yaw1, 1.7) < 1e-5);
        assert_eq!(lock1, Some((ship, 0.5)));

        // Ship turns past TAU (e.g. 6.0 rad) -> wraps cleanly without drift.
        let (yaw2, lock2) = resolve_transport_facing_lock(lock1, Some((ship, 6.0)), yaw1, false);
        let expected = (6.0_f32 + 0.5).rem_euclid(std::f32::consts::TAU);
        assert!(angle_diff(yaw2, expected) < 1e-5);
        assert_eq!(lock2, Some((ship, 0.5)));

        // Player actively moves or aims in combat -> clears lock and lets player turn freely.
        let (yaw_move, lock_move) =
            resolve_transport_facing_lock(lock2, Some((ship, 6.0)), 2.2, true);
        assert!(angle_diff(yaw_move, 2.2) < 1e-5);
        assert_eq!(lock_move, None);

        // Stopping again re-locks onto the new deck-relative heading.
        let (yaw_relock, lock_new) =
            resolve_transport_facing_lock(lock_move, Some((ship, 6.0)), 2.2, false);
        assert!(angle_diff(yaw_relock, 2.2) < 1e-5);
        assert!(lock_new.is_some());

        // Disembarking preserves last world yaw and clears lock.
        let (yaw_off, lock_off) = resolve_transport_facing_lock(lock_new, None, yaw_relock, false);
        assert!(angle_diff(yaw_off, 2.2) < 1e-5);
        assert_eq!(lock_off, None);
    }
}
