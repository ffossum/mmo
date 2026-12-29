use std::sync::OnceLock;

use avian3d::prelude::*;
use bevy::prelude::*;
pub use mmo_protocol::{
    CHARACTER_CYLINDER_LENGTH, CHARACTER_HALF_HEIGHT, CHARACTER_RADIUS, CharacterState,
    DEFAULT_TICK_RATE_HZ, InputCommand, NetEntityId, SKIN_WIDTH, TransportId,
};

use crate::transport::ActiveTransports;

pub const SIM_TICK_RATE_HZ: u16 = DEFAULT_TICK_RATE_HZ;
pub const SIM_DT: f32 = 1.0 / (SIM_TICK_RATE_HZ as f32);

pub const RUN_SPEED: f32 = 7.0;
pub const BACKPEDAL_MULTIPLIER: f32 = 0.65;
/// Movement speed multiplier while actively casting a spell (matches backpedal speed).
pub const CAST_MOVE_SPEED_MULTIPLIER: f32 = BACKPEDAL_MULTIPLIER;
pub const AIR_CONTROL_ACCEL: f32 = 8.0;
pub const JUMP_VELOCITY: f32 = 8.0;
pub const GRAVITY: f32 = -24.0;
pub const MAX_SLOPE_ANGLE_RAD: f32 = 45.0_f32.to_radians();
pub const STEP_HEIGHT: f32 = 0.45;
pub const GROUND_PROBE_DISTANCE: f32 = 0.08;
pub const MAX_SLIDE_ITERATIONS: usize = 4;

#[derive(PhysicsLayer, Default, Clone, Copy, Debug)]
pub enum GameLayer {
    #[default]
    Default,
    WorldStatic,
    MovingPlatform,
    Player,
}

/// Latest movement input applied on the next `FixedUpdate` tick.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq)]
pub struct PendingInput(pub InputCommand);

/// Returns the cached character capsule collider used for spatial queries (avoids per-tick allocation).
#[must_use]
pub fn character_collider() -> &'static Collider {
    static CAPSULE: OnceLock<Collider> = OnceLock::new();
    CAPSULE.get_or_init(|| Collider::capsule(CHARACTER_RADIUS, CHARACTER_CYLINDER_LENGTH))
}

/// Returns a `SpatialQueryFilter` matching only static world geometry (terrain, obstacles, caves).
#[must_use]
pub fn world_static_filter() -> SpatialQueryFilter {
    SpatialQueryFilter::from_mask(GameLayer::WorldStatic)
}

/// Returns a `SpatialQueryFilter` matching all walkable/solid world surfaces (static world geometry
/// plus kinematic moving platforms/transports).
#[must_use]
pub fn world_solid_filter() -> SpatialQueryFilter {
    SpatialQueryFilter::from_mask([GameLayer::WorldStatic, GameLayer::MovingPlatform])
}

#[inline]
fn is_walkable_normal(normal: Vec3) -> bool {
    normal.y >= MAX_SLOPE_ANGLE_RAD.cos()
}

fn cast_capsule(
    spatial_query: &SpatialQuery,
    capsule: &Collider,
    origin: Vec3,
    direction: Dir3,
    max_distance: f32,
    filter: &SpatialQueryFilter,
) -> Option<ShapeHitData> {
    if max_distance <= f32::EPSILON {
        return None;
    }
    let config = ShapeCastConfig::from_max_distance(max_distance);
    spatial_query.cast_shape(capsule, origin, Quat::IDENTITY, direction, &config, filter)
}

fn check_ground(
    spatial_query: &SpatialQuery,
    capsule: &Collider,
    position: Vec3,
    filter: &SpatialQueryFilter,
) -> Option<ShapeHitData> {
    let hit = cast_capsule(
        spatial_query,
        capsule,
        position + Vec3::Y * SKIN_WIDTH,
        Dir3::NEG_Y,
        SKIN_WIDTH + GROUND_PROBE_DISTANCE,
        filter,
    )?;
    if is_walkable_normal(hit.normal1) {
        Some(hit)
    } else {
        None
    }
}

/// Pure fixed-timestep kinematic character controller using `avian3d` `SpatialQuery` (static world).
#[must_use]
pub fn step_character(
    state: CharacterState,
    raw_input: InputCommand,
    dt: f32,
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> CharacterState {
    step_character_with_casting(state, raw_input, dt, false, spatial_query, filter)
}

/// Pure fixed-timestep kinematic character controller supporting slowed movement while casting.
#[must_use]
pub fn step_character_with_casting(
    state: CharacterState,
    raw_input: InputCommand,
    dt: f32,
    is_casting: bool,
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> CharacterState {
    let empty_transports = ActiveTransports::default();
    step_character_full(
        state,
        raw_input,
        dt,
        is_casting,
        spatial_query,
        filter,
        &empty_transports,
    )
}

/// Full fixed-timestep kinematic character controller supporting casting slow AND deterministic
/// kinematic moving platforms (carry, boarding/disembarking, jump-off velocity inheritance, and
/// disabling idle physics sleep while riding a transport).
#[must_use]
pub fn step_character_full(
    state: CharacterState,
    raw_input: InputCommand,
    dt: f32,
    is_casting: bool,
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
    transports: &ActiveTransports,
) -> CharacterState {
    let input = raw_input.sanitized();

    // Idle physics sleep: grounded stationary characters on STATIC ground with neutral input skip
    // all spatial queries. Characters standing on a moving transport NEVER idle-sleep so carry
    // updates run every tick (while `set_if_neq` still suppresses replication while docked!).
    if state.grounded
        && state.standing_on.is_none()
        && state.velocity == Vec3::ZERO
        && input.move_forward == 0.0
        && input.move_right == 0.0
        && !input.jump
    {
        return CharacterState {
            yaw: input.yaw,
            ..state
        };
    }

    let capsule = character_collider();

    let mut pos = state.position;
    let mut vel = state.velocity;

    // 0. Kinematic platform carry: if standing on a transport on the previous tick, carry the
    // character directly to the transport's exact current tick pose using transport-local coords
    // (zero accumulated drift on rotating ships), swept against static obstacles for safety.
    let carried_transport_pose = state
        .standing_on
        .and_then(|tid| transports.curr_pose(tid).map(|pose| (tid, pose)));
    if let Some((_, curr_pose)) = carried_transport_pose {
        let carried_pos = curr_pose.transform_point(state.transport_local_pos);
        let carry_delta = carried_pos - pos;
        let carry_dist = carry_delta.length();
        if carry_dist > 1e-5 {
            if let Ok(dir) = Dir3::new(carry_delta / carry_dist) {
                let static_only = world_static_filter();
                if let Some(hit) = cast_capsule(
                    spatial_query,
                    capsule,
                    pos,
                    dir,
                    carry_dist + SKIN_WIDTH,
                    &static_only,
                ) {
                    let travel = (hit.distance - SKIN_WIDTH).max(0.0);
                    pos += *dir * travel;
                } else {
                    pos = carried_pos;
                }
            }
        } else {
            pos = carried_pos;
        }
    }

    // 1. Ground check (skip sticking to ground when actively moving upward from a jump).
    let ground_hit = if vel.y <= 0.1 {
        check_ground(spatial_query, capsule, pos, filter)
    } else {
        None
    };
    let mut grounded = ground_hit.is_some();

    // 2. Compute omni-directional horizontal wish velocity (V Rising style: 100% run speed
    // in all directions while facing cursor; uniformly slowed to 0.65x while casting).
    let yaw_rot = Quat::from_rotation_y(input.yaw);
    let forward = yaw_rot * Vec3::NEG_Z;
    let right = yaw_rot * Vec3::X;

    let speed_mult = if is_casting {
        CAST_MOVE_SPEED_MULTIPLIER
    } else {
        1.0
    };
    let wish_horiz =
        (forward * input.move_forward + right * input.move_right) * (RUN_SPEED * speed_mult);

    // 3. Apply Classic WoW ground responsiveness vs airborne gravity.
    if grounded {
        vel.x = wish_horiz.x;
        vel.z = wish_horiz.z;
        if input.jump {
            vel.y = JUMP_VELOCITY;
            // Inherit horizontal (and upward) deck velocity when jumping off a moving transport
            // so jumping straight up on a cruising ship carries momentum naturally with the deck.
            let jump_transport_pose = ground_hit
                .and_then(|hit| transports.transport_for_entity(hit.entity))
                .or(state.standing_on)
                .and_then(|tid| transports.curr_pose(tid));
            if let Some(tpose) = jump_transport_pose {
                let deck_vel = tpose.velocity_at_world_point(pos);
                vel.x += deck_vel.x;
                vel.z += deck_vel.z;
                if deck_vel.y > 0.0 {
                    vel.y += deck_vel.y;
                }
            }
            grounded = false;
        } else {
            vel.y = 0.0;
        }
    } else {
        // Gentle air steering while preserving jump commitment.
        let horiz = Vec3::new(vel.x, 0.0, vel.z);
        let delta = wish_horiz - horiz;
        let max_delta = AIR_CONTROL_ACCEL * dt;
        let clamped = if delta.length_squared() > max_delta * max_delta {
            delta.normalize() * max_delta
        } else {
            delta
        };
        vel.x += clamped.x;
        vel.z += clamped.z;
        vel.y += GRAVITY * dt;
    }

    // 4. Horizontal collide-and-slide (with step-up when grounded).
    let mut remaining_horiz = Vec3::new(vel.x * dt, 0.0, vel.z * dt);
    if remaining_horiz.length_squared() > 1e-8 {
        pos = move_horizontal_with_slide(
            spatial_query,
            capsule,
            pos,
            &mut remaining_horiz,
            &mut vel,
            grounded,
            filter,
        );
    }

    // 5. Vertical movement (gravity / jumping) and ground snap on slopes/decks.
    let mut support_entity: Option<Entity> = None;
    if grounded {
        // Project onto descending slopes, steps, or transport decks within STEP_HEIGHT.
        let snap_origin = pos + Vec3::Y * SKIN_WIDTH;
        let snap_dist = SKIN_WIDTH + STEP_HEIGHT;
        if let Some(hit) = cast_capsule(
            spatial_query,
            capsule,
            snap_origin,
            Dir3::NEG_Y,
            snap_dist,
            filter,
        ) && is_walkable_normal(hit.normal1)
        {
            pos.y = snap_origin.y - (hit.distance - SKIN_WIDTH).max(0.0);
            vel.y = 0.0;
            grounded = true;
            support_entity = Some(hit.entity);
        } else {
            // Walked off a ledge or ship deck.
            grounded = false;
        }
    } else {
        let dy = vel.y * dt;
        if dy.abs() > 1e-6 {
            let dir = if dy > 0.0 { Dir3::Y } else { Dir3::NEG_Y };
            let dist = dy.abs();
            if let Some(hit) =
                cast_capsule(spatial_query, capsule, pos, dir, dist + SKIN_WIDTH, filter)
            {
                let travel = (hit.distance - SKIN_WIDTH).max(0.0);
                pos.y += dy.signum() * travel;
                if dy < 0.0 && is_walkable_normal(hit.normal1) {
                    vel.y = 0.0;
                    grounded = true;
                    support_entity = Some(hit.entity);
                } else if dy > 0.0 {
                    vel.y = 0.0;
                } else {
                    // Hit a steep slope while falling: slide horizontally away from normal.
                    let n = hit.normal1;
                    let into = vel.dot(n);
                    if into < 0.0 {
                        vel -= n * into;
                    }
                }
            } else {
                pos.y += dy;
            }
        }
    }

    // 6. Compute transport-relative attachment for deterministic carry, rollback, and remote interp.
    let standing_on = if grounded {
        support_entity.and_then(|e| transports.transport_for_entity(e))
    } else {
        None
    };

    let (transport_local_pos, transport_local_yaw) = if let Some(tid) = standing_on
        && let Some(curr_pose) = transports.curr_pose(tid)
    {
        (
            curr_pose.inverse_transform_point(pos),
            (input.yaw - curr_pose.yaw).rem_euclid(std::f32::consts::TAU),
        )
    } else {
        (Vec3::ZERO, 0.0)
    };

    CharacterState {
        position: pos,
        velocity: vel,
        yaw: input.yaw,
        grounded,
        standing_on,
        transport_local_pos,
        transport_local_yaw,
    }
}

fn move_horizontal_with_slide(
    spatial_query: &SpatialQuery,
    capsule: &Collider,
    mut pos: Vec3,
    remaining: &mut Vec3,
    vel: &mut Vec3,
    grounded: bool,
    filter: &SpatialQueryFilter,
) -> Vec3 {
    for _ in 0..MAX_SLIDE_ITERATIONS {
        let dist = remaining.length();
        if dist <= 1e-5 {
            break;
        }
        let Ok(dir) = Dir3::new(*remaining / dist) else {
            break;
        };

        // Lift slightly before horizontal sweep when grounded so shallow slopes don't snag.
        let hit = cast_capsule(spatial_query, capsule, pos, dir, dist + SKIN_WIDTH, filter);

        let Some(hit) = hit else {
            pos += *remaining;
            *remaining = Vec3::ZERO;
            break;
        };

        let travel = (hit.distance - SKIN_WIDTH).max(0.0);
        let normal = hit.normal1;

        // Try stepping up onto walkable ledges or climbing walkable slopes when grounded.
        if grounded
            && let Some(stepped_pos) = try_step_up(spatial_query, capsule, pos, *remaining, filter)
        {
            pos = stepped_pos;
            *remaining = Vec3::ZERO;
            break;
        }

        // Advance right up to the obstacle, then slide along its tangent.
        pos += *dir * travel;
        let leftover = (dist - travel).max(0.0);
        if leftover <= 1e-5 {
            *remaining = Vec3::ZERO;
            break;
        }

        // For non-walkable walls, project horizontally so we never climb steep faces.
        let slide_normal = if is_walkable_normal(normal) {
            normal
        } else {
            Vec3::new(normal.x, 0.0, normal.z).normalize_or_zero()
        };

        if slide_normal == Vec3::ZERO {
            *remaining = Vec3::ZERO;
            break;
        }

        let slide_vec = *dir * leftover;
        let into = slide_vec.dot(slide_normal);
        let projected = if into < 0.0 {
            slide_vec - slide_normal * into
        } else {
            slide_vec
        };
        *remaining = Vec3::new(projected.x, 0.0, projected.z);

        let vel_into = Vec3::new(vel.x, 0.0, vel.z).dot(slide_normal);
        if vel_into < 0.0 {
            vel.x -= slide_normal.x * vel_into;
            vel.z -= slide_normal.z * vel_into;
        }
    }

    pos
}

fn try_step_up(
    spatial_query: &SpatialQuery,
    capsule: &Collider,
    origin: Vec3,
    move_vec: Vec3,
    filter: &SpatialQueryFilter,
) -> Option<Vec3> {
    let dist = move_vec.length();
    let dir = Dir3::new(move_vec / dist).ok()?;

    // 1. Check ceiling clearance up to STEP_HEIGHT.
    let lift = match cast_capsule(
        spatial_query,
        capsule,
        origin,
        Dir3::Y,
        STEP_HEIGHT + SKIN_WIDTH,
        filter,
    ) {
        Some(hit) => (hit.distance - SKIN_WIDTH).max(0.0),
        None => STEP_HEIGHT,
    };
    if lift < 0.02 {
        return None;
    }

    let elevated = origin + Vec3::Y * lift;

    // 2. Sweep forward at the elevated height.
    let forward_travel = match cast_capsule(
        spatial_query,
        capsule,
        elevated,
        dir,
        dist + SKIN_WIDTH,
        filter,
    ) {
        Some(hit) => (hit.distance - SKIN_WIDTH).max(0.0),
        None => dist,
    };
    if forward_travel < 0.02 {
        return None;
    }

    let forward_pos = elevated + *dir * forward_travel;

    // 3. Cast downward to land cleanly on the stepped surface.
    let down_hit = cast_capsule(
        spatial_query,
        capsule,
        forward_pos,
        Dir3::NEG_Y,
        lift + SKIN_WIDTH + 0.05,
        filter,
    )?;

    if !is_walkable_normal(down_hit.normal1) {
        return None;
    }

    let land_y = forward_pos.y - (down_hit.distance - SKIN_WIDTH).max(0.0);
    // Reject if step did not actually raise or move meaningfully onto a walkable surface.
    if land_y - origin.y > STEP_HEIGHT + 0.02 {
        return None;
    }

    Some(Vec3::new(forward_pos.x, land_y, forward_pos.z))
}
