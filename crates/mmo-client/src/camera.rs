use bevy::input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use mmo_sim::WorldTerrainConfig;

use crate::characters::{CharacterVisual, CharacterVisualSet};

const MOUSE_SENSITIVITY: f32 = 0.0052;
const ZOOM_SPEED: f32 = 1.6;
const MIN_PITCH: f32 = 0.35;
const MAX_PITCH: f32 = 1.32;
const CAMERA_TARGET_HEIGHT: f32 = 0.65;

/// System set for camera input updates read on the same frame by aiming & movement input.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CameraControlSet;

/// System set where `OrbitCamera` commits its final rendered world `Transform` for the frame.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CameraTransformSet;

/// High-angled V Rising–style orbit camera with a free cursor that temporarily locks & hides
/// strictly while RMB is held to rotate the camera.
#[derive(Component, Debug)]
pub struct OrbitCamera {
    /// Camera horizontal orbit yaw in radians (0 looks toward -Z).
    pub camera_yaw: f32,
    /// Camera vertical pitch in radians (high downward angle by default).
    pub pitch: f32,
    /// Orbit distance from the character.
    pub distance: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    /// Persisted character facing yaw in radians (used while RMB is held or cursor leaves window).
    pub character_yaw: f32,
    /// True while RMB is held and the OS cursor is locked/hidden for smooth camera rotation.
    pub rmb_orbiting: bool,
    /// Cursor position saved when entering RMB orbit so Windows (`CursorGrabMode::Confined`)
    /// restores the cursor cleanly to its original spot on release.
    pub saved_cursor_pos: Option<Vec2>,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            camera_yaw: 0.0,
            pitch: 0.85, // ~49 deg high-angle overview
            distance: 14.5,
            min_distance: 7.0,
            max_distance: 28.0,
            character_yaw: 0.0,
            rmb_orbiting: false,
            saved_cursor_pos: None,
        }
    }
}

/// Manages the high-angled free-cursor orbit camera (hold RMB to lock cursor & orbit, scroll to zoom).
pub struct OrbitCameraPlugin;

impl Plugin for OrbitCameraPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_orbit_camera).add_systems(
            Update,
            (
                update_orbit_controls.in_set(CameraControlSet),
                position_orbit_camera
                    .in_set(CameraTransformSet)
                    .after(CameraControlSet)
                    .after(CharacterVisualSet),
            ),
        );
    }
}

fn spawn_orbit_camera(mut commands: Commands) {
    commands.spawn((
        Name::new("OrbitCamera"),
        Camera3d::default(),
        OrbitCamera::default(),
        Transform::from_xyz(0.0, 11.5, 9.5).looking_at(Vec3::new(0.0, 0.65, 0.0), Vec3::Y),
    ));
}

fn set_cursor_locked(cursor: &mut CursorOptions, locked: bool) {
    if locked {
        cursor.visible = false;
        cursor.grab_mode = CursorGrabMode::Locked;
    } else {
        cursor.visible = true;
        cursor.grab_mode = CursorGrabMode::None;
    }
}

fn update_orbit_controls(
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut motion_reader: MessageReader<MouseMotion>,
    mut wheel_reader: MessageReader<MouseWheel>,
    mut windows: Query<(&mut Window, &mut CursorOptions), With<PrimaryWindow>>,
    mut cameras: Query<&mut OrbitCamera>,
) {
    let Ok(mut cam) = cameras.single_mut() else {
        return;
    };

    let mut mouse_delta = Vec2::ZERO;
    for ev in motion_reader.read() {
        mouse_delta += ev.delta;
    }

    if let Ok((mut window, mut cursor)) = windows.single_mut() {
        let should_orbit = window.focused && mouse_buttons.pressed(MouseButton::Right);
        if should_orbit != cam.rmb_orbiting {
            cam.rmb_orbiting = should_orbit;
            if should_orbit {
                cam.saved_cursor_pos = window.cursor_position();
            } else if let Some(saved_pos) = cam.saved_cursor_pos.take() {
                window.set_cursor_position(Some(saved_pos));
            }
            set_cursor_locked(&mut cursor, should_orbit);
        }
    } else {
        cam.rmb_orbiting = mouse_buttons.pressed(MouseButton::Right);
    }

    if cam.rmb_orbiting && mouse_delta != Vec2::ZERO {
        cam.camera_yaw =
            (cam.camera_yaw - mouse_delta.x * MOUSE_SENSITIVITY).rem_euclid(std::f32::consts::TAU);
        cam.pitch = (cam.pitch + mouse_delta.y * MOUSE_SENSITIVITY).clamp(MIN_PITCH, MAX_PITCH);
    }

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
        .map(|(_, tf)| tf.translation + Vec3::Y * CAMERA_TARGET_HEIGHT)
        .unwrap_or(Vec3::new(0.0, 1.5, 0.0));

    let rot = Quat::from_rotation_y(cam.camera_yaw) * Quat::from_rotation_x(-cam.pitch);
    let offset = rot * Vec3::new(0.0, 0.0, cam.distance);
    let mut cam_pos = target + offset;

    // Prevent camera from dipping underneath the terrain surface.
    let min_y = terrain.sample_height(cam_pos.x, cam_pos.z) + 0.5;
    if cam_pos.y < min_y {
        cam_pos.y = min_y;
    }

    *cam_transform = Transform::from_translation(cam_pos).looking_at(target, Vec3::Y);
}
