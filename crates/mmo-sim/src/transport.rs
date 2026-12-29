//! Tick-deterministic kinematic moving platforms & transports (elevators, lifts, and multi-deck
//! ships) evaluated identically on `mmo-server` and `mmo-client` from `(TransportId, tick)`
//! (ADR-021).

use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

use avian3d::prelude::*;
use bevy::prelude::*;
use mmo_protocol::TransportId;

use crate::mesh_collider::{load_glb_collision_mesh, resolve_asset_path};
use crate::movement::{GameLayer, SIM_TICK_RATE_HZ};
use crate::zone_manifest::{
    TransportGeometryManifest, TransportManifest, TransportPathManifest, TransportWaypoint,
    ZoneManifest,
};

/// Instantaneous kinematic pose and velocity of a moving transport at a given simulation tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransportPose {
    pub translation: Vec3,
    pub rotation: Quat,
    pub yaw: f32,
    /// Instantaneous linear velocity of the transport origin in zone-local world space (m/s).
    pub linear_velocity: Vec3,
    /// Instantaneous angular velocity around `+Y` (rad/s).
    pub angular_velocity_y: f32,
}

impl Default for TransportPose {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            yaw: 0.0,
            linear_velocity: Vec3::ZERO,
            angular_velocity_y: 0.0,
        }
    }
}

impl TransportPose {
    /// Transforms a point from this transport's local space into zone-local world space.
    #[must_use]
    pub fn transform_point(&self, local: Vec3) -> Vec3 {
        self.translation + self.rotation * local
    }

    /// Transforms a point from zone-local world space into this transport's local space.
    #[must_use]
    pub fn inverse_transform_point(&self, world: Vec3) -> Vec3 {
        self.rotation.inverse() * (world - self.translation)
    }

    /// Returns the instantaneous world-space velocity of a deck point `world_point` on this
    /// transport (including tangential velocity from yaw rotation).
    #[must_use]
    pub fn velocity_at_world_point(&self, world_point: Vec3) -> Vec3 {
        let r = world_point - self.translation;
        let omega = Vec3::new(0.0, self.angular_velocity_y, 0.0);
        self.linear_velocity + omega.cross(r)
    }

    #[must_use]
    pub fn to_transform(&self) -> Transform {
        Transform::from_translation(self.translation).with_rotation(self.rotation)
    }
}

/// Marker component placed on every kinematic transport collider entity spawned by `mmo-sim`.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransportCollider(pub TransportId);

/// Per-transport runtime state tracked for the current fixed simulation tick.
#[derive(Debug, Clone, Copy)]
pub struct ActiveTransportEntry {
    pub entity: Entity,
    pub prev_pose: TransportPose,
    pub curr_pose: TransportPose,
}

/// Resource mapping `TransportId` <-> collider `Entity` and holding the exact previous & current
/// tick poses for every moving transport in the active zone.
#[derive(Resource, Debug, Default, Clone)]
pub struct ActiveTransports {
    by_id: HashMap<TransportId, ActiveTransportEntry>,
    by_entity: HashMap<Entity, TransportId>,
}

impl ActiveTransports {
    pub fn clear(&mut self) {
        self.by_id.clear();
        self.by_entity.clear();
    }

    pub fn insert(&mut self, id: TransportId, entity: Entity, pose: TransportPose) {
        self.by_id.insert(
            id,
            ActiveTransportEntry {
                entity,
                prev_pose: pose,
                curr_pose: pose,
            },
        );
        self.by_entity.insert(entity, id);
    }

    pub fn update_poses(
        &mut self,
        id: TransportId,
        prev_pose: TransportPose,
        curr_pose: TransportPose,
    ) {
        if let Some(entry) = self.by_id.get_mut(&id) {
            entry.prev_pose = prev_pose;
            entry.curr_pose = curr_pose;
        }
    }

    #[must_use]
    pub fn get(&self, id: TransportId) -> Option<&ActiveTransportEntry> {
        self.by_id.get(&id)
    }

    #[must_use]
    pub fn curr_pose(&self, id: TransportId) -> Option<TransportPose> {
        self.by_id.get(&id).map(|e| e.curr_pose)
    }

    #[must_use]
    pub fn transport_for_entity(&self, entity: Entity) -> Option<TransportId> {
        self.by_entity.get(&entity).copied()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }
}

/// Returns the total periodic cycle duration (in seconds, `f64`) of a transport path.
#[must_use]
pub fn transport_cycle_duration_secs(path: &TransportPathManifest) -> f64 {
    match path {
        TransportPathManifest::Elevator {
            travel_secs,
            dwell_bottom_secs,
            dwell_top_secs,
            ..
        } => {
            f64::from(*dwell_bottom_secs)
                + 2.0 * f64::from(*travel_secs)
                + f64::from(*dwell_top_secs)
        }
        TransportPathManifest::WaypointLoop { waypoints } => waypoints
            .iter()
            .map(|wp| f64::from(wp.dwell_secs) + f64::from(wp.travel_secs))
            .sum(),
    }
}

/// Evaluates the exact deterministic pose of `manifest` at continuous simulation tick `tick_f64`.
///
/// Pass integer `tick as f64` for fixed-tick physics (`mmo-sim` / `mmo-server`), and
/// `(tick as f64 - 1.0) + overstep_fraction as f64` for sub-frame visual interpolation
/// (`mmo-client`), guaranteeing zero drift across server, prediction, rollback, and visuals.
#[must_use]
pub fn evaluate_transport_pose(
    manifest: &TransportManifest,
    tick_f64: f64,
    tick_rate_hz: f64,
) -> TransportPose {
    let cycle_secs = transport_cycle_duration_secs(&manifest.path);
    if cycle_secs <= f64::EPSILON || tick_rate_hz <= f64::EPSILON {
        return TransportPose::default();
    }

    let t_cycle = (tick_f64 / tick_rate_hz).rem_euclid(cycle_secs);
    match &manifest.path {
        TransportPathManifest::Elevator {
            bottom,
            top,
            yaw_deg,
            travel_secs,
            dwell_bottom_secs,
            dwell_top_secs,
        } => evaluate_elevator_pose(
            Vec3::from_array(*bottom),
            Vec3::from_array(*top),
            yaw_deg.to_radians(),
            f64::from(*travel_secs),
            f64::from(*dwell_bottom_secs),
            f64::from(*dwell_top_secs),
            t_cycle,
        ),
        TransportPathManifest::WaypointLoop { waypoints } => {
            evaluate_waypoint_loop_pose(waypoints, t_cycle)
        }
    }
}

/// Convenience wrapper evaluating a transport at integer simulation tick `tick` at `SIM_TICK_RATE_HZ`.
#[must_use]
pub fn evaluate_transport_pose_at_tick(manifest: &TransportManifest, tick: u64) -> TransportPose {
    evaluate_transport_pose(manifest, tick as f64, f64::from(SIM_TICK_RATE_HZ))
}

fn evaluate_elevator_pose(
    bottom: Vec3,
    top: Vec3,
    yaw: f32,
    travel: f64,
    dwell_bottom: f64,
    dwell_top: f64,
    t: f64,
) -> TransportPose {
    let rotation = Quat::from_rotation_y(yaw);
    let span = top - bottom;

    let (s, ds_dt) = if t < dwell_bottom {
        (0.0, 0.0)
    } else if t < dwell_bottom + travel {
        let u = ((t - dwell_bottom) / travel).clamp(0.0, 1.0);
        let (ease, dease_du) = segment_ease(u, true, true);
        (ease, dease_du / travel)
    } else if t < dwell_bottom + travel + dwell_top {
        (1.0, 0.0)
    } else {
        let u = ((t - dwell_bottom - travel - dwell_top) / travel).clamp(0.0, 1.0);
        let (ease, dease_du) = segment_ease(u, true, true);
        (1.0 - ease, -dease_du / travel)
    };

    TransportPose {
        translation: bottom + span * (s as f32),
        rotation,
        yaw: yaw.rem_euclid(std::f32::consts::TAU),
        linear_velocity: span * (ds_dt as f32),
        angular_velocity_y: 0.0,
    }
}

fn evaluate_waypoint_loop_pose(waypoints: &[TransportWaypoint], t: f64) -> TransportPose {
    let n = waypoints.len();
    if n == 0 {
        return TransportPose::default();
    }
    if n == 1 {
        let yaw = waypoints[0].yaw_deg.unwrap_or(0.0).to_radians();
        return TransportPose {
            translation: Vec3::from_array(waypoints[0].position),
            rotation: Quat::from_rotation_y(yaw),
            yaw: yaw.rem_euclid(std::f32::consts::TAU),
            linear_velocity: Vec3::ZERO,
            angular_velocity_y: 0.0,
        };
    }

    let mut elapsed = 0.0_f64;
    for i in 0..n {
        let next = (i + 1) % n;
        let wp_a = &waypoints[i];
        let wp_b = &waypoints[next];
        let dwell = f64::from(wp_a.dwell_secs);
        let travel = f64::from(wp_a.travel_secs);

        let pos_a = Vec3::from_array(wp_a.position);
        let pos_b = Vec3::from_array(wp_b.position);
        let yaw_a = resolve_waypoint_yaw(waypoints, i);
        let yaw_b = resolve_waypoint_yaw(waypoints, next);

        if t < elapsed + dwell {
            let yaw = (yaw_a as f32).rem_euclid(std::f32::consts::TAU);
            return TransportPose {
                translation: pos_a,
                rotation: Quat::from_rotation_y(yaw),
                yaw,
                linear_velocity: Vec3::ZERO,
                angular_velocity_y: 0.0,
            };
        }
        elapsed += dwell;

        if t < elapsed + travel || i + 1 == n {
            let u = ((t - elapsed) / travel).clamp(0.0, 1.0);
            let ease_in = wp_a.dwell_secs > 0.0;
            let ease_out = wp_b.dwell_secs > 0.0;
            let (s, ds_du) = segment_ease(u, ease_in, ease_out);
            let ds_dt = ds_du / travel;

            let span = pos_b - pos_a;
            let translation = pos_a + span * (s as f32);
            let linear_velocity = span * (ds_dt as f32);

            let delta_yaw = shortest_angle_delta_f64(yaw_a, yaw_b);
            let yaw = ((yaw_a + delta_yaw * s).rem_euclid(TAU)) as f32;
            let angular_velocity_y = (delta_yaw * ds_dt) as f32;

            return TransportPose {
                translation,
                rotation: Quat::from_rotation_y(yaw),
                yaw,
                linear_velocity,
                angular_velocity_y,
            };
        }
        elapsed += travel;
    }

    TransportPose::default()
}

/// Smooth easing curve returning `(s(u), ds/du)` over `u in [0, 1]` with `s(0) = 0`, `s(1) = 1`.
fn segment_ease(u: f64, ease_in: bool, ease_out: bool) -> (f64, f64) {
    match (ease_in, ease_out) {
        (true, true) => {
            let s = 0.5 * (1.0 - (PI * u).cos());
            let ds = 0.5 * PI * (PI * u).sin();
            (s, ds)
        }
        (true, false) => {
            let s = 1.0 - (FRAC_PI_2 * u).cos();
            let ds = FRAC_PI_2 * (FRAC_PI_2 * u).sin();
            (s, ds)
        }
        (false, true) => {
            let s = (FRAC_PI_2 * u).sin();
            let ds = FRAC_PI_2 * (FRAC_PI_2 * u).cos();
            (s, ds)
        }
        (false, false) => (u, 1.0),
    }
}

fn resolve_waypoint_yaw(waypoints: &[TransportWaypoint], idx: usize) -> f64 {
    if let Some(deg) = waypoints[idx].yaw_deg {
        return f64::from(deg).to_radians().rem_euclid(TAU);
    }
    let next = (idx + 1) % waypoints.len();
    let dx = f64::from(waypoints[next].position[0] - waypoints[idx].position[0]);
    let dz = f64::from(waypoints[next].position[2] - waypoints[idx].position[2]);
    if dx * dx + dz * dz < 1e-8 {
        return 0.0;
    }
    // Bevy forward is `-Z`, matching `mmo_sim::combat::yaw_toward`.
    (-dx).atan2(-dz).rem_euclid(TAU)
}

fn shortest_angle_delta_f64(start: f64, end: f64) -> f64 {
    let mut delta = (end - start).rem_euclid(TAU);
    if delta > PI {
        delta -= TAU;
    }
    delta
}

/// Builds the `avian3d` collider for a `TransportManifest` (compound boxes or `.col.glb` trimesh).
pub fn build_transport_collider(manifest: &TransportManifest) -> Collider {
    match &manifest.geometry {
        TransportGeometryManifest::CompoundBoxes { parts } => {
            let shapes: Vec<(Vec3, Quat, Collider)> = parts
                .iter()
                .filter(|p| p.solid)
                .map(|p| {
                    (
                        Vec3::from_array(p.offset),
                        Quat::IDENTITY,
                        Collider::cuboid(
                            p.half_extents[0] * 2.0,
                            p.half_extents[1] * 2.0,
                            p.half_extents[2] * 2.0,
                        ),
                    )
                })
                .collect();
            Collider::compound(shapes)
        }
        TransportGeometryManifest::MeshAsset {
            collision_asset, ..
        } => {
            let col_path = resolve_asset_path(collision_asset);
            let mesh = load_glb_collision_mesh(&col_path).unwrap_or_else(|err| {
                panic!(
                    "failed to load collision mesh '{}' for transport '{}' ({}): {err}",
                    collision_asset,
                    manifest.name,
                    col_path.display()
                )
            });
            mesh.to_collider().unwrap_or_else(|err| {
                panic!(
                    "failed to build trimesh collider for transport '{}': {err}",
                    manifest.name
                )
            })
        }
    }
}

/// Spawns kinematic `avian3d` colliders for every transport declared in `ZoneManifest`.
pub fn spawn_zone_transports(
    commands: &mut Commands,
    manifest: &ZoneManifest,
    active_transports: &mut ActiveTransports,
) {
    active_transports.clear();
    for transport in &manifest.transports {
        let collider = build_transport_collider(transport);
        let initial_pose = evaluate_transport_pose_at_tick(transport, 0);
        let entity = commands
            .spawn((
                TransportCollider(transport.id),
                RigidBody::Kinematic,
                collider,
                CollisionLayers::new(GameLayer::MovingPlatform, LayerMask::ALL),
                initial_pose.to_transform(),
                Position(initial_pose.translation),
                Rotation(initial_pose.rotation),
            ))
            .id();
        active_transports.insert(transport.id, entity, initial_pose);
    }
}

/// Updates every kinematic transport collider to its exact deterministic pose for the current
/// `SimTick` inside `FixedPreUpdate` (immediately before `avian3d`'s `PhysicsSchedule` refreshes
/// `ColliderTree` for `SimSet::Step`).
pub fn update_transport_colliders(
    sim_tick: Res<crate::SimTick>,
    manifest: Res<ZoneManifest>,
    mut active_transports: ResMut<ActiveTransports>,
    mut transforms: Query<(&mut Transform, &mut Position, &mut Rotation), With<TransportCollider>>,
) {
    let tick_f64 = sim_tick.0.raw() as f64;
    let hz = f64::from(SIM_TICK_RATE_HZ);

    for transport in &manifest.transports {
        let prev_pose = evaluate_transport_pose(transport, tick_f64 - 1.0, hz);
        let curr_pose = evaluate_transport_pose(transport, tick_f64, hz);
        active_transports.update_poses(transport.id, prev_pose, curr_pose);

        if let Some(entry) = active_transports.get(transport.id)
            && let Ok((mut tf, mut pos, mut rot)) = transforms.get_mut(entry.entity)
        {
            if tf.translation != curr_pose.translation {
                tf.translation = curr_pose.translation;
            }
            if tf.rotation != curr_pose.rotation {
                tf.rotation = curr_pose.rotation;
            }
            if pos.0 != curr_pose.translation {
                pos.0 = curr_pose.translation;
            }
            let target_rot = Rotation(curr_pose.rotation);
            if *rot != target_rot {
                *rot = target_rot;
            }
        }
    }
}
