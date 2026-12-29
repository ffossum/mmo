use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::ids::{EntityId, TransportId};

/// Capsule geometry (`total_height = 1.0 + 2 * 0.4 = 1.8m`, center-to-feet = `0.9m`).
pub const CHARACTER_RADIUS: f32 = 0.4;
pub const CHARACTER_CYLINDER_LENGTH: f32 = 1.0;
pub const CHARACTER_HALF_HEIGHT: f32 = CHARACTER_CYLINDER_LENGTH * 0.5 + CHARACTER_RADIUS;
pub const SKIN_WIDTH: f32 = 0.02;

/// Tolerant rollback thresholds (prevents micro-jitter rollbacks from tiny float drift).
pub const ROLLBACK_POSITION_EPSILON: f32 = 0.02;
pub const ROLLBACK_VELOCITY_EPSILON: f32 = 0.1;

/// Stable network entity identity replicated to clients.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub struct NetEntityId(pub EntityId);

/// Visual metadata replicated once for geometric PoC characters.
#[derive(Component, Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
pub struct PlayerAppearance {
    pub display_name: String,
    pub archetype: String,
    pub color_rgba: [f32; 4],
}

impl Default for PlayerAppearance {
    fn default() -> Self {
        Self {
            display_name: "Adventurer".to_string(),
            archetype: "player_capsule".to_string(),
            color_rgba: [0.25, 0.65, 0.95, 1.0],
        }
    }
}

/// Authoritative kinematic character state stepped identically on server and client (`mmo-sim`)
/// and replicated via `lightyear` (`Predicted` locally, `Interpolated` on remote clients).
///
/// When standing on a moving transport (`standing_on == Some(id)`), `transport_local_pos` and
/// `transport_local_yaw` record the capsule's pose in that transport's local frame so rollbacks
/// and remote interpolation remain rock-solid on moving elevators and ships under latency, while
/// `position` and `yaw` remain synchronized in zone-local world space for combat and queries.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct CharacterState {
    /// Capsule center in zone-local world space.
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub grounded: bool,
    /// Deterministic transport currently carrying this character, if any.
    pub standing_on: Option<TransportId>,
    /// Capsule center in the carrying transport's local frame (zero when `standing_on` is `None`).
    pub transport_local_pos: Vec3,
    /// Character yaw relative to the carrying transport's yaw (zero when `standing_on` is `None`).
    pub transport_local_yaw: f32,
}

impl CharacterState {
    /// Spawns a character with its feet resting cleanly at `ground_y` on static world geometry.
    #[must_use]
    pub fn standing_at(x: f32, ground_y: f32, z: f32, yaw: f32) -> Self {
        Self {
            position: Vec3::new(x, ground_y + CHARACTER_HALF_HEIGHT + SKIN_WIDTH, z),
            velocity: Vec3::ZERO,
            yaw,
            grounded: true,
            standing_on: None,
            transport_local_pos: Vec3::ZERO,
            transport_local_yaw: 0.0,
        }
    }
}

/// Shortest-arc angular interpolation between two yaw angles in radians.
#[must_use]
pub fn lerp_angle(start: f32, end: f32, t: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let mut delta = (end - start).rem_euclid(tau);
    if delta > std::f32::consts::PI {
        delta -= tau;
    }
    (start + delta * t).rem_euclid(tau)
}

/// Interpolation function used by `lightyear` for remote `Interpolated` players.
///
/// When both endpoints stand on the same transport, interpolates transport-local coordinates so
/// remote riders stay locked to the deck with zero latency drag. Across a single-tick boarding or
/// disembarking boundary (`start.standing_on != end.standing_on`), falls back cleanly to world
/// space (`standing_on: None`) to avoid blending against zeroed local coordinates.
#[must_use]
pub fn lerp_character_state(start: CharacterState, end: CharacterState, t: f32) -> CharacterState {
    let position = start.position.lerp(end.position, t);
    let velocity = start.velocity.lerp(end.velocity, t);
    let yaw = lerp_angle(start.yaw, end.yaw, t);
    let grounded = if t < 0.5 {
        start.grounded
    } else {
        end.grounded
    };

    if let (Some(start_id), Some(end_id)) = (start.standing_on, end.standing_on)
        && start_id == end_id
    {
        CharacterState {
            position,
            velocity,
            yaw,
            grounded,
            standing_on: Some(start_id),
            transport_local_pos: start.transport_local_pos.lerp(end.transport_local_pos, t),
            transport_local_yaw: lerp_angle(start.transport_local_yaw, end.transport_local_yaw, t),
        }
    } else {
        CharacterState {
            position,
            velocity,
            yaw,
            grounded,
            standing_on: None,
            transport_local_pos: Vec3::ZERO,
            transport_local_yaw: 0.0,
        }
    }
}

/// Tolerant rollback predicate used by `lightyear` prediction to avoid spurious rollbacks.
///
/// Compares transport-local position when both states ride the same transport (eliminating
/// platform-velocity error amplification) and rolls back immediately if transport attachment or
/// grounded state disagrees.
#[must_use]
pub fn should_rollback_character_state(
    confirmed: &CharacterState,
    predicted: &CharacterState,
) -> bool {
    if confirmed.standing_on != predicted.standing_on || confirmed.grounded != predicted.grounded {
        return true;
    }

    let pos_err_sq = if confirmed.standing_on.is_some() {
        confirmed
            .transport_local_pos
            .distance_squared(predicted.transport_local_pos)
    } else {
        confirmed.position.distance_squared(predicted.position)
    };

    pos_err_sq > ROLLBACK_POSITION_EPSILON * ROLLBACK_POSITION_EPSILON
        || confirmed.velocity.distance_squared(predicted.velocity)
            > ROLLBACK_VELOCITY_EPSILON * ROLLBACK_VELOCITY_EPSILON
}
