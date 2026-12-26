use bevy::input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use mmo_sim::WorldTerrainConfig;

use crate::characters::CharacterVisual;

const MOUSE_SENSITIVITY: f32 = 0.0055;
const ZOOM_SPEED: f32 = 1.4;
const MIN_PITCH: f32 = -0.25;
const MAX_PITCH: f32 = 1.35;
/// Drag distance (in pixels) before holding RMB engages camera-aligned mouse-look.
const RMB_LOOK_DRAG_THRESHOLD_PX: f32 = 3.0;
/// Hold duration (in seconds) before holding RMB stationary engages camera-aligned mouse-look,
/// keeping quick RMB clicks free for right-click-to-target/auto-attack without snapping facing.
const RMB_LOOK_HOLD_DELAY_SECS: f32 = 0.14;

/// System set for camera input updates that `PlayerInputPlugin` reads on the same frame.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CameraControlSet;

/// Classic WoW–style third-person orbit camera component.
#[derive(Component, Debug)]
pub struct OrbitCamera {
    /// Camera horizontal orbit yaw in radians (0 looks toward -Z).
    pub camera_yaw: f32,
    /// Camera vertical pitch in radians (positive looks downward from above).
    pub pitch: f32,
    /// Orbit distance behind the character.
    pub distance: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    /// Persisted character facing yaw in radians (used when stationary with no target).
    pub character_yaw: f32,
    /// True while RMB mouse-look override is engaged (dragged or held past click threshold).
    pub rmb_look_active: bool,
    rmb_held_secs: f32,
    rmb_drag_px: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            camera_yaw: 0.0,
            pitch: 0.35,
            distance: 9.5,
            min_distance: 3.5,
            max_distance: 24.0,
            character_yaw: 0.0,
            rmb_look_active: false,
            rmb_held_secs: 0.0,
            rmb_drag_px: 0.0,
        }
    }
}

/// Manages the free third-person orbit camera (LMB/RMB drag orbit, scroll zoom, terrain clearance).
pub struct OrbitCameraPlugin;

impl Plugin for OrbitCameraPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_orbit_camera).add_systems(
            Update,
            (
                update_orbit_controls.in_set(CameraControlSet),
                position_orbit_camera.after(CameraControlSet),
            ),
        );
    }
}

fn spawn_orbit_camera(mut commands: Commands) {
    commands.spawn((
        Name::new("OrbitCamera"),
        Camera3d::default(),
        OrbitCamera::default(),
        Transform::from_xyz(0.0, 5.0, 10.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
    ));
}

fn update_orbit_controls(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut motion_reader: MessageReader<MouseMotion>,
    mut wheel_reader: MessageReader<MouseWheel>,
    mut cameras: Query<&mut OrbitCamera>,
) {
    let Ok(mut cam) = cameras.single_mut() else {
        return;
    };

    let mut mouse_delta = Vec2::ZERO;
    for ev in motion_reader.read() {
        mouse_delta += ev.delta;
    }

    let rmb = mouse_buttons.pressed(MouseButton::Right);
    let lmb = mouse_buttons.pressed(MouseButton::Left);

    if (rmb || lmb) && mouse_delta != Vec2::ZERO {
        cam.camera_yaw =
            (cam.camera_yaw - mouse_delta.x * MOUSE_SENSITIVITY).rem_euclid(std::f32::consts::TAU);
        cam.pitch = (cam.pitch + mouse_delta.y * MOUSE_SENSITIVITY).clamp(MIN_PITCH, MAX_PITCH);
    }

    if rmb {
        cam.rmb_held_secs += time.delta_secs();
        cam.rmb_drag_px += mouse_delta.length();
        let any_move_key = keys.pressed(KeyCode::KeyW)
            || keys.pressed(KeyCode::KeyS)
            || keys.pressed(KeyCode::KeyA)
            || keys.pressed(KeyCode::KeyD)
            || keys.pressed(KeyCode::ArrowUp)
            || keys.pressed(KeyCode::ArrowDown)
            || keys.pressed(KeyCode::ArrowLeft)
            || keys.pressed(KeyCode::ArrowRight)
            || lmb;
        if cam.rmb_drag_px >= RMB_LOOK_DRAG_THRESHOLD_PX
            || cam.rmb_held_secs >= RMB_LOOK_HOLD_DELAY_SECS
            || any_move_key
        {
            cam.rmb_look_active = true;
        }
    } else {
        cam.rmb_look_active = false;
        cam.rmb_held_secs = 0.0;
        cam.rmb_drag_px = 0.0;
    }

    // Scroll-wheel zoom.
    for ev in wheel_reader.read() {
        let scroll = match ev.unit {
            MouseScrollUnit::Line => ev.y,
            MouseScrollUnit::Pixel => ev.y * 0.02,
        };
        cam.distance =
            (cam.distance - scroll * ZOOM_SPEED).clamp(cam.min_distance, cam.max_distance);
    }
}

fn position_orbit_camera(
    terrain: Res<WorldTerrainConfig>,
    visuals: Query<(&CharacterVisual, &Transform), Without<OrbitCamera>>,
    mut cameras: Query<(&OrbitCamera, &mut Transform)>,
) {
    let Ok((cam, mut cam_transform)) = cameras.single_mut() else {
        return;
    };

    let target = visuals
        .iter()
        .find(|(v, _)| v.is_local)
        .map(|(_, tf)| tf.translation + Vec3::Y * 0.65)
        .unwrap_or(Vec3::new(0.0, 1.5, 0.0));

    let rot = Quat::from_rotation_y(cam.camera_yaw) * Quat::from_rotation_x(-cam.pitch);
    let offset = rot * Vec3::new(0.0, 0.0, cam.distance);
    let mut cam_pos = target + offset;

    // Prevent camera from dipping underneath the terrain surface.
    let min_y = terrain.sample_height(cam_pos.x, cam_pos.z) + 0.35;
    if cam_pos.y < min_y {
        cam_pos.y = min_y;
    }

    *cam_transform = Transform::from_translation(cam_pos).looking_at(target, Vec3::Y);
}
