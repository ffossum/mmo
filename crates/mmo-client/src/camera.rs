use bevy::input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use mmo_sim::WorldTerrainConfig;

use crate::characters::CharacterVisual;

const MOUSE_SENSITIVITY: f32 = 0.0055;
const KEYBOARD_TURN_SPEED: f32 = 2.6;
const ZOOM_SPEED: f32 = 1.4;
const MIN_PITCH: f32 = -0.25;
const MAX_PITCH: f32 = 1.35;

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
    /// Local character facing yaw in radians (updated by RMB drag or A/D turning).
    pub character_yaw: f32,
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
        }
    }
}

/// Manages the Classic WoW third-person orbit camera (RMB turn, LMB orbit, scroll zoom).
pub struct OrbitCameraPlugin;

impl Plugin for OrbitCameraPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_orbit_camera).add_systems(
            Update,
            (update_orbit_controls, position_orbit_camera).chain(),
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

        if rmb {
            cam.character_yaw = cam.camera_yaw;
        }
    }

    // Classic WoW keyboard turning with A/D when RMB is not held.
    if !rmb {
        let mut turn = 0.0;
        if keys.pressed(KeyCode::KeyA) {
            turn += 1.0;
        }
        if keys.pressed(KeyCode::KeyD) {
            turn -= 1.0;
        }
        if turn != 0.0 {
            let delta = turn * KEYBOARD_TURN_SPEED * time.delta_secs();
            cam.character_yaw = (cam.character_yaw + delta).rem_euclid(std::f32::consts::TAU);
            if !lmb {
                cam.camera_yaw = (cam.camera_yaw + delta).rem_euclid(std::f32::consts::TAU);
            }
        }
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
