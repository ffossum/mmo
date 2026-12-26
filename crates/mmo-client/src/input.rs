use bevy::prelude::*;
use lightyear::prelude::client::input::InputSystems;
use mmo_protocol::{CastState, CharacterState, CombatVitals, InputCommand, NetEntityId};
use mmo_sim::{forward_from_yaw, yaw_toward};

use crate::camera::{CameraControlSet, OrbitCamera};
use crate::net::{DesiredInput, LocalPlayerEntity};

/// Latches edge-triggered jump presses from variable-FPS `Update` frames so quick Space taps
/// are never lost between 30 Hz `FixedPreUpdate` ticks.
#[derive(Resource, Debug, Default)]
struct JumpLatch(bool);

/// Captures camera-relative WASD + Space inputs with 3-tier automatic facing:
/// 1. RMB mouse-look active -> face camera direction (with 65% backpedal when moving backward).
/// 2. Actively casting a spell at another unit -> face the spell's target while moving
///    camera-relative (movement speed is slowed to backpedal speed in `mmo-sim`).
/// 3. Otherwise (with or without a selected target) -> auto-turn into movement direction at 100%.
pub struct PlayerInputPlugin;

impl Plugin for PlayerInputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<JumpLatch>()
            .add_systems(Update, sample_keyboard_and_facing.after(CameraControlSet))
            .add_systems(
                FixedPreUpdate,
                consume_jump_latch.after(InputSystems::WriteClientInputs),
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
    pub rmb_look_active: bool,
    pub player_pos: Vec3,
    /// World position of the target of an active spell cast (`None` when not casting or self-casting).
    pub cast_target_pos: Option<Vec3>,
    pub jump: bool,
}

/// Pure facing & camera-relative movement projection shared between live input and unit tests.
///
/// Priority:
/// 1. `rmb_look_active`: face `camera_yaw` directly.
/// 2. `cast_target_pos`: face the spell target while moving camera-relative.
/// 3. Free movement (whether targeted or untargeted): turn into the camera-relative movement
///    direction and run forward at 100% speed; keep `prev_character_yaw` when stationary.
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

    if ctx.rmb_look_active {
        return InputCommand {
            move_forward: ctx.cam_forward_axis,
            move_right: ctx.cam_right_axis,
            yaw: ctx.camera_yaw,
            jump: ctx.jump,
        }
        .sanitized();
    }

    if let Some(target_pos) = ctx.cast_target_pos {
        let target_yaw = yaw_toward(ctx.player_pos, target_pos).unwrap_or(ctx.prev_character_yaw);
        let char_forward = forward_from_yaw(target_yaw);
        let char_right = Quat::from_rotation_y(target_yaw) * Vec3::X;
        return InputCommand {
            move_forward: wish_world.dot(char_forward),
            move_right: wish_world.dot(char_right),
            yaw: target_yaw,
            jump: ctx.jump,
        }
        .sanitized();
    }

    // Free run (even when a target is selected): rotate into movement direction at 100% speed.
    if wish_world.length_squared() > 1e-6 {
        let run_yaw = yaw_toward(Vec3::ZERO, wish_world).unwrap_or(ctx.prev_character_yaw);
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
    &'a NetEntityId,
    &'a CharacterState,
    Option<&'a CombatVitals>,
    Option<&'a CastState>,
);

#[allow(clippy::too_many_arguments)]
fn sample_keyboard_and_facing(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut jump_latch: ResMut<JumpLatch>,
    local_player: Res<LocalPlayerEntity>,
    local_query: Query<LocalPlayerInputItem<'_>>,
    units: Query<(&NetEntityId, &CharacterState)>,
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
    // Holding LMB + RMB simultaneously runs forward along camera direction.
    if mouse_buttons.pressed(MouseButton::Left) && mouse_buttons.pressed(MouseButton::Right) {
        forward = 1.0;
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

    let (player_pos, player_alive, cast_target_pos) = local_player
        .0
        .and_then(|e| local_query.get(e).ok())
        .map(|(local_id, state, vitals, cast_state)| {
            let alive = vitals.is_none_or(|v| v.alive);
            let cast_target_pos = cast_state
                .and_then(|c| c.0)
                .and_then(|active| active.target_id)
                .filter(|&tid| tid != local_id.0)
                .and_then(|tid| {
                    units.iter().find_map(|(id, t_state)| {
                        if id.0 == tid {
                            Some(t_state.position)
                        } else {
                            None
                        }
                    })
                });
            (state.position, alive, cast_target_pos)
        })
        .unwrap_or((Vec3::ZERO, true, None));

    if !player_alive {
        desired.0 = InputCommand {
            yaw: cam.character_yaw,
            ..Default::default()
        };
        return;
    }

    let cmd = compute_character_input(CharacterInputContext {
        cam_forward_axis: forward,
        cam_right_axis: right,
        camera_yaw: cam.camera_yaw,
        prev_character_yaw: cam.character_yaw,
        rmb_look_active: cam.rmb_look_active,
        player_pos,
        cast_target_pos,
        jump: jump_latch.0 || keys.pressed(KeyCode::Space),
    });
    cam.character_yaw = cmd.yaw;
    desired.0 = cmd;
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
    fn non_casting_movement_turns_into_camera_relative_direction_at_full_speed() {
        // Camera looking -Z (yaw = 0); pressing S runs toward +Z (yaw = PI) at full forward speed.
        let cmd_s = compute_character_input(CharacterInputContext {
            cam_forward_axis: -1.0,
            cam_right_axis: 0.0,
            camera_yaw: 0.0,
            prev_character_yaw: 0.0,
            rmb_look_active: false,
            player_pos: Vec3::ZERO,
            cast_target_pos: None,
            jump: false,
        });
        assert!(angle_diff(cmd_s.yaw, std::f32::consts::PI) < 1e-4);
        assert!((cmd_s.move_forward - 1.0).abs() < 1e-5);
        assert!(cmd_s.move_right.abs() < 1e-5);

        // Pressing A turns left (-X -> yaw = +PI/2) at full forward speed.
        let cmd_a = compute_character_input(CharacterInputContext {
            cam_forward_axis: 0.0,
            cam_right_axis: -1.0,
            camera_yaw: 0.0,
            prev_character_yaw: 0.0,
            rmb_look_active: false,
            player_pos: Vec3::ZERO,
            cast_target_pos: None,
            jump: false,
        });
        assert!(angle_diff(cmd_a.yaw, std::f32::consts::FRAC_PI_2) < 1e-4);
        assert!((cmd_a.move_forward - 1.0).abs() < 1e-5);
    }

    #[test]
    fn active_cast_faces_spell_target_while_moving_camera_relative() {
        // Spell target is to the east (+X). Camera looks north (-Z -> yaw = 0).
        let target_pos = Vec3::new(10.0, 0.0, 0.0);
        let expected_yaw = yaw_toward(Vec3::ZERO, target_pos).unwrap();

        // Pressing A moves -X (away from target) while keeping facing locked on target.
        let cmd_away = compute_character_input(CharacterInputContext {
            cam_forward_axis: 0.0,
            cam_right_axis: -1.0,
            camera_yaw: 0.0,
            prev_character_yaw: 0.0,
            rmb_look_active: false,
            player_pos: Vec3::ZERO,
            cast_target_pos: Some(target_pos),
            jump: false,
        });
        assert!(angle_diff(cmd_away.yaw, expected_yaw) < 1e-4);
        assert!((cmd_away.move_forward + 1.0).abs() < 1e-4);
        assert!(cmd_away.move_right.abs() < 1e-4);

        // Pressing W moves -Z (left of east-facing character) -> move_right = -1.
        let cmd_strafe = compute_character_input(CharacterInputContext {
            cam_forward_axis: 1.0,
            cam_right_axis: 0.0,
            camera_yaw: 0.0,
            prev_character_yaw: 0.0,
            rmb_look_active: false,
            player_pos: Vec3::ZERO,
            cast_target_pos: Some(target_pos),
            jump: false,
        });
        assert!(angle_diff(cmd_strafe.yaw, expected_yaw) < 1e-4);
        assert!(cmd_strafe.move_forward.abs() < 1e-4);
        assert!((cmd_strafe.move_right + 1.0).abs() < 1e-4);
    }

    #[test]
    fn rmb_mouse_look_overrides_cast_target_facing() {
        let target_pos = Vec3::new(10.0, 0.0, 0.0); // east
        let camera_yaw = 1.2;
        let cmd = compute_character_input(CharacterInputContext {
            cam_forward_axis: -1.0,
            cam_right_axis: 0.0,
            camera_yaw,
            prev_character_yaw: 0.0,
            rmb_look_active: true,
            player_pos: Vec3::ZERO,
            cast_target_pos: Some(target_pos),
            jump: false,
        });
        assert!(angle_diff(cmd.yaw, camera_yaw) < 1e-4);
        assert!((cmd.move_forward + 1.0).abs() < 1e-5);
        assert!(cmd.move_right.abs() < 1e-5);
    }
}
