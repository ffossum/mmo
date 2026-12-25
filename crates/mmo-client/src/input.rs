use bevy::prelude::*;
use lightyear::prelude::client::input::InputSystems;
use mmo_protocol::InputCommand;

use crate::camera::OrbitCamera;
use crate::net::DesiredInput;

/// Latches edge-triggered jump presses from variable-FPS `Update` frames so quick Space taps
/// are never lost between 30 Hz `FixedPreUpdate` ticks.
#[derive(Resource, Debug, Default)]
struct JumpLatch(bool);

/// Captures Classic WoW–style WASD/QE + Space + mouse-facing inputs into `DesiredInput`.
pub struct PlayerInputPlugin;

impl Plugin for PlayerInputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<JumpLatch>()
            .add_systems(Update, sample_keyboard_and_facing)
            .add_systems(
                FixedPreUpdate,
                consume_jump_latch.after(InputSystems::WriteClientInputs),
            );
    }
}

fn sample_keyboard_and_facing(
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut jump_latch: ResMut<JumpLatch>,
    cameras: Query<&OrbitCamera>,
    mut desired: ResMut<DesiredInput>,
) {
    let mut forward = 0.0_f32;
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) {
        forward += 1.0;
    }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) {
        forward -= 1.0;
    }
    // Classic WoW: holding LMB + RMB simultaneously runs forward.
    if mouse_buttons.pressed(MouseButton::Left) && mouse_buttons.pressed(MouseButton::Right) {
        forward = 1.0;
    }

    let mut right = 0.0_f32;
    if keys.pressed(KeyCode::KeyE) {
        right += 1.0;
    }
    if keys.pressed(KeyCode::KeyQ) {
        right -= 1.0;
    }
    // When RMB is held, A/D strafe instead of keyboard-turning.
    if mouse_buttons.pressed(MouseButton::Right) {
        if keys.pressed(KeyCode::KeyD) {
            right += 1.0;
        }
        if keys.pressed(KeyCode::KeyA) {
            right -= 1.0;
        }
    }

    if keys.just_pressed(KeyCode::Space) {
        jump_latch.0 = true;
    }

    let yaw = cameras.single().map(|cam| cam.character_yaw).unwrap_or(0.0);

    desired.0 = InputCommand {
        move_forward: forward,
        move_right: right,
        yaw,
        jump: jump_latch.0 || keys.pressed(KeyCode::Space),
    }
    .sanitized();
}

fn consume_jump_latch(mut jump_latch: ResMut<JumpLatch>) {
    jump_latch.0 = false;
}
