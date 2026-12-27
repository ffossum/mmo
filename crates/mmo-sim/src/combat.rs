use avian3d::prelude::*;
use bevy::prelude::*;
use mmo_protocol::{
    AbilityId, ActionErrorKind, ActiveTelegraph, CHARACTER_CYLINDER_LENGTH, CHARACTER_HALF_HEIGHT,
    CHARACTER_RADIUS, CombatCooldowns, CombatVitals, EntityId, Faction, TelegraphShape,
};

/// Vertical chest offset above capsule center where projectiles launch from.
pub const PROJECTILE_MUZZLE_OFFSET_Y: f32 = 0.25;
/// Forward offset in front of capsule center where projectiles spawn.
pub const PROJECTILE_MUZZLE_FORWARD: f32 = 0.55;
/// Eye height above capsule center used for 3D line-of-sight checks between units.
pub const LINE_OF_SIGHT_EYE_OFFSET_Y: f32 = 0.55;

/// Returns `true` if there is an unobstructed 3D line of sight between `from_pos` and `to_pos`
/// (measured at eye height `pos.y + LINE_OF_SIGHT_EYE_OFFSET_Y`) against static world geometry.
///
/// Prevents NPCs and attacks from seeing or engaging through cave roofs, walls, pillars, or hills.
#[must_use]
pub fn has_line_of_sight(
    from_pos: Vec3,
    to_pos: Vec3,
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> bool {
    let start = from_pos + Vec3::Y * LINE_OF_SIGHT_EYE_OFFSET_Y;
    let end = to_pos + Vec3::Y * LINE_OF_SIGHT_EYE_OFFSET_Y;
    let delta = end - start;
    let dist = delta.length();
    if dist < 1e-4 {
        return true;
    }
    let Ok(dir) = Dir3::new(delta / dist) else {
        return true;
    };
    // Small endpoint margin so a target standing flush against a wall isn't occluded by that wall.
    let check_dist = (dist - 0.15).max(0.01);
    spatial_query
        .cast_ray(start, dir, check_dist, true, filter)
        .is_none()
}

/// Unit horizontal forward direction matching `mmo-sim`'s movement yaw convention (`yaw = 0` -> `-Z`).
#[must_use]
pub fn forward_from_yaw(yaw: f32) -> Vec3 {
    Quat::from_rotation_y(yaw) * Vec3::NEG_Z
}

/// Computes the horizontal facing yaw from `from` toward `to` (`yaw = 0` -> `-Z`).
#[must_use]
pub fn yaw_toward(from: Vec3, to: Vec3) -> Option<f32> {
    let dx = to.x - from.x;
    let dz = to.z - from.z;
    if dx * dx + dz * dz < 1e-6 {
        return None;
    }
    Some((-dx).atan2(-dz).rem_euclid(std::f32::consts::TAU))
}

/// Horizontal (XZ) distance between two world positions.
#[must_use]
pub fn horizontal_distance(a: Vec3, b: Vec3) -> f32 {
    Vec2::new(b.x - a.x, b.z - a.z).length()
}

/// Returns `true` when `target_pos` lies within `max_half_angle_rad` of `caster_yaw`.
#[must_use]
pub fn is_facing_target(
    caster_pos: Vec3,
    caster_yaw: f32,
    target_pos: Vec3,
    max_half_angle_rad: f32,
) -> bool {
    let to_target = Vec3::new(
        target_pos.x - caster_pos.x,
        0.0,
        target_pos.z - caster_pos.z,
    );
    let dist_sq = to_target.length_squared();
    if dist_sq < 0.15 * 0.15 {
        return true;
    }
    let forward = forward_from_yaw(caster_yaw);
    let dir = to_target / dist_sq.sqrt();
    forward.dot(dir) >= max_half_angle_rad.cos()
}

/// Lightweight unit hitbox snapshot for pure skillshot collision & AoE resolution.
#[derive(Debug, Clone, Copy)]
pub struct UnitHitbox {
    pub entity_id: EntityId,
    pub position: Vec3,
    pub faction: Faction,
    pub alive: bool,
}

/// Validates whether a unit can start using/casting an aimed ability right now.
pub fn validate_ability_start(
    ability: AbilityId,
    vitals: CombatVitals,
    cooldowns: CombatCooldowns,
    is_casting: bool,
) -> Result<(), ActionErrorKind> {
    let spec = ability.spec();
    if !vitals.alive {
        return Err(ActionErrorKind::CasterDead);
    }
    if is_casting {
        return Err(ActionErrorKind::AlreadyCasting);
    }
    if spec.triggers_gcd && cooldowns.gcd_remaining_ticks > 0 {
        return Err(ActionErrorKind::OnGcd);
    }
    if cooldowns.remaining_for(ability) > 0 {
        return Err(ActionErrorKind::OnCooldown);
    }
    if vitals.mana < spec.mana_cost {
        return Err(ActionErrorKind::NotEnoughMana);
    }
    Ok(())
}

/// Validates whether a casted spell can complete (caster still alive and has enough mana).
pub fn validate_cast_completion(
    ability: AbilityId,
    vitals: CombatVitals,
) -> Result<(), ActionErrorKind> {
    if !vitals.alive {
        return Err(ActionErrorKind::CasterDead);
    }
    if vitals.mana < ability.spec().mana_cost {
        return Err(ActionErrorKind::NotEnoughMana);
    }
    Ok(())
}

/// Resolves all alive hostile units struck by a frontal melee cleave cone.
#[must_use]
pub fn resolve_melee_cleave_hits(
    caster_pos: Vec3,
    aim_yaw: f32,
    range: f32,
    half_angle_rad: f32,
    caster_id: EntityId,
    caster_faction: Faction,
    targets: &[UnitHitbox],
) -> Vec<EntityId> {
    let effective_range = range + CHARACTER_RADIUS;
    let mut hits = Vec::new();
    for t in targets {
        if t.entity_id == caster_id || !t.alive || !caster_faction.is_hostile_to(t.faction) {
            continue;
        }
        if (t.position.y - caster_pos.y).abs() > 2.2 {
            continue;
        }
        if horizontal_distance(caster_pos, t.position) <= effective_range
            && is_facing_target(caster_pos, aim_yaw, t.position, half_angle_rad)
        {
            hits.push(t.entity_id);
        }
    }
    hits
}

/// Clamps an aimed ground point to `max_range` horizontally from `caster_pos` and snaps its height
/// onto the playable static floor surface via multi-hit `SpatialQuery`.
///
/// Multi-hit floor selection handles caves, overhangs, and bridges cleanly: among all upward-facing
/// walkable surfaces (`normal.y >= 0.45`) at `(x, z)`, it picks the highest surface at or below
/// `raw_point.y + 0.45` so indoor AoEs stay on the cave floor instead of snapping up onto a roof.
#[must_use]
pub fn clamp_ground_aim_point(
    caster_pos: Vec3,
    raw_point: Vec3,
    max_range: f32,
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> Vec3 {
    const MAX_FLOOR_HITS: usize = 12;
    const STEP_EPSILON: f32 = 0.03;
    const WALKABLE_NORMAL_Y: f32 = 0.45;

    let horiz = Vec2::new(raw_point.x - caster_pos.x, raw_point.z - caster_pos.z);
    let clamped_horiz = if horiz.length() > max_range && max_range > 0.0 {
        horiz.normalize() * max_range
    } else {
        horiz
    };
    let x = caster_pos.x + clamped_horiz.x;
    let z = caster_pos.z + clamped_horiz.y;

    let probe_top = caster_pos.y.max(raw_point.y) + 12.0;
    let probe_bottom = caster_pos.y.min(raw_point.y) - 12.0;
    let total_span = (probe_top - probe_bottom).max(1.0);
    let ceiling_cap = raw_point.y + 0.45;

    let mut highest_below_cap: Option<f32> = None;
    let mut lowest_above_cap: Option<f32> = None;
    let mut traveled = 0.0_f32;

    for _ in 0..MAX_FLOOR_HITS {
        let remaining = total_span - traveled;
        if remaining <= STEP_EPSILON {
            break;
        }
        let origin = Vec3::new(x, probe_top - traveled, z);
        let Some(hit) = spatial_query.cast_ray(origin, Dir3::NEG_Y, remaining, false, filter)
        else {
            break;
        };
        let total_dist = traveled + hit.distance;
        let hit_y = probe_top - total_dist;

        if hit.normal.y >= WALKABLE_NORMAL_Y {
            if hit_y <= ceiling_cap {
                highest_below_cap = Some(highest_below_cap.map_or(hit_y, |prev| prev.max(hit_y)));
            } else {
                lowest_above_cap = Some(lowest_above_cap.map_or(hit_y, |prev| prev.min(hit_y)));
            }
        }

        traveled = total_dist + STEP_EPSILON;
    }

    if let Some(y) = highest_below_cap.or(lowest_above_cap) {
        Vec3::new(x, y, z)
    } else {
        Vec3::new(x, raw_point.y, z)
    }
}

/// Resolves all alive units inside a ground-targeted circular AoE (hostile blast or friendly heal).
#[must_use]
pub fn resolve_ground_aoe_hits(
    center: Vec3,
    radius: f32,
    is_heal: bool,
    caster_id: EntityId,
    caster_faction: Faction,
    targets: &[UnitHitbox],
) -> Vec<EntityId> {
    let effective_radius = radius + CHARACTER_RADIUS;
    let mut hits = Vec::new();
    for t in targets {
        if !t.alive {
            continue;
        }
        let faction_ok = if is_heal {
            t.entity_id == caster_id || caster_faction.is_friendly_to(t.faction)
        } else {
            t.entity_id != caster_id && caster_faction.is_hostile_to(t.faction)
        };
        if !faction_ok {
            continue;
        }
        if (t.position.y - center.y).abs() > 3.2 {
            continue;
        }
        if horizontal_distance(center, t.position) <= effective_radius {
            hits.push(t.entity_id);
        }
    }
    hits
}

/// Resolves all alive hostile units standing inside a completed enemy attack telegraph.
#[must_use]
pub fn resolve_telegraph_hits(
    telegraph: &ActiveTelegraph,
    attacker_id: EntityId,
    attacker_faction: Faction,
    targets: &[UnitHitbox],
) -> Vec<EntityId> {
    match telegraph.shape {
        TelegraphShape::Cone {
            range,
            half_angle_rad,
        } => resolve_melee_cleave_hits(
            telegraph.origin,
            telegraph.yaw,
            range,
            half_angle_rad,
            attacker_id,
            attacker_faction,
            targets,
        ),
        TelegraphShape::Circle { radius } => resolve_ground_aoe_hits(
            telegraph.origin,
            radius,
            false,
            attacker_id,
            attacker_faction,
            targets,
        ),
    }
}

/// Outcome of advancing a server-authoritative projectile by one fixed timestep.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ProjectileStepOutcome {
    InFlight(Vec3),
    HitWorld(Vec3),
    HitUnit { unit_id: EntityId, impact_pos: Vec3 },
}

/// Sweeps a projectile segment `start -> start + velocity * dt` against static world geometry and
/// alive hostile unit capsules, returning whichever collision happens earliest (no tunneling).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn step_projectile_segment(
    start_pos: Vec3,
    velocity: Vec3,
    dt: f32,
    hit_radius: f32,
    owner_id: EntityId,
    owner_faction: Faction,
    targets: &[UnitHitbox],
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> ProjectileStepOutcome {
    let step = velocity * dt;
    let step_len = step.length();
    if step_len < 1e-5 {
        return ProjectileStepOutcome::InFlight(start_pos);
    }
    let Ok(dir) = Dir3::new(step / step_len) else {
        return ProjectileStepOutcome::InFlight(start_pos);
    };

    let world_hit_dist = spatial_query
        .cast_ray(start_pos, dir, step_len, true, filter)
        .map(|h| h.distance);

    let combined_radius = CHARACTER_RADIUS + hit_radius;
    let mut best_unit: Option<(f32, EntityId)> = None;
    for t in targets {
        if t.entity_id == owner_id || !t.alive || !owner_faction.is_hostile_to(t.faction) {
            continue;
        }
        if let Some(dist) =
            ray_hits_vertical_capsule(start_pos, *dir, step_len, t.position, combined_radius)
            && best_unit.is_none_or(|(prev, _)| dist < prev)
        {
            best_unit = Some((dist, t.entity_id));
        }
    }

    match (best_unit, world_hit_dist) {
        (Some((u_dist, unit_id)), Some(w_dist)) if u_dist <= w_dist => {
            ProjectileStepOutcome::HitUnit {
                unit_id,
                impact_pos: start_pos + *dir * u_dist,
            }
        }
        (Some((u_dist, unit_id)), None) => ProjectileStepOutcome::HitUnit {
            unit_id,
            impact_pos: start_pos + *dir * u_dist,
        },
        (_, Some(w_dist)) => ProjectileStepOutcome::HitWorld(start_pos + *dir * w_dist),
        (None, None) => ProjectileStepOutcome::InFlight(start_pos + step),
    }
}

/// Result of casting the player's cursor/crosshair ray into the 3D world.
#[derive(Debug, Clone, Copy)]
pub struct CrosshairHit {
    /// Exact 3D point for projectile convergence (unit hit, world hit, or far ray endpoint).
    pub aim_point: Vec3,
    /// Ground/world hit point for ground-targeted AoEs.
    pub ground_point: Vec3,
    /// Surface normal at the static world hit (`Vec3::Y` when no static world surface was hit).
    pub hit_normal: Vec3,
    /// Unit currently under the crosshair (for reticle color & target info readout).
    pub hovered_unit: Option<EntityId>,
}

/// Casts a cursor/crosshair ray against static world geometry and unit capsules.
///
/// When `indoor_cutaway_y` is `Some(max_y)` (the local player is standing under a cut-away roof
/// or overhang), the ray pierces through overhead roof shells (`hit_point.y > max_y`), downward-
/// facing ceilings (`normal.y < -0.25`), and hollow trimesh backfaces (`ray_dir.dot(normal) > 0.0`)
/// so aiming lands cleanly on the cave floor, interior walls, and enemies at the player's level.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn raycast_crosshair_aim(
    ray_origin: Vec3,
    ray_dir: Dir3,
    max_distance: f32,
    indoor_cutaway_y: Option<f32>,
    local_entity_id: Option<EntityId>,
    targets: &[UnitHitbox],
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> CrosshairHit {
    let world_hit = cast_world_ray_with_cutaway(
        ray_origin,
        ray_dir,
        max_distance,
        indoor_cutaway_y,
        spatial_query,
        filter,
    );
    let (world_dist, hit_normal) = match world_hit {
        Some((dist, normal)) => (dist, normal),
        None => (max_distance, Vec3::Y),
    };
    let ground_point = ray_origin + *ray_dir * world_dist;

    let mut best_unit: Option<(f32, EntityId)> = None;
    for t in targets {
        if Some(t.entity_id) == local_entity_id || !t.alive {
            continue;
        }
        // While standing under a cut-away roof, ignore units up on the hidden rooftop above.
        if let Some(max_y) = indoor_cutaway_y
            && t.position.y - CHARACTER_HALF_HEIGHT > max_y
        {
            continue;
        }
        if let Some(dist) = ray_hits_vertical_capsule(
            ray_origin,
            *ray_dir,
            world_dist,
            t.position,
            CHARACTER_RADIUS + 0.18,
        ) && best_unit.is_none_or(|(prev, _)| dist < prev)
        {
            best_unit = Some((dist, t.entity_id));
        }
    }

    match best_unit {
        Some((u_dist, unit_id)) => CrosshairHit {
            aim_point: ray_origin + *ray_dir * u_dist,
            ground_point: if world_hit.is_some() {
                ground_point
            } else {
                ray_origin + *ray_dir * u_dist
            },
            hit_normal,
            hovered_unit: Some(unit_id),
        },
        None => CrosshairHit {
            aim_point: ground_point,
            ground_point,
            hit_normal,
            hovered_unit: None,
        },
    }
}

fn cast_world_ray_with_cutaway(
    ray_origin: Vec3,
    ray_dir: Dir3,
    max_distance: f32,
    indoor_cutaway_y: Option<f32>,
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> Option<(f32, Vec3)> {
    let Some(max_y) = indoor_cutaway_y else {
        return spatial_query
            .cast_ray(ray_origin, ray_dir, max_distance, true, filter)
            .map(|h| (h.distance, h.normal));
    };

    const MAX_PIERCE_HITS: usize = 16;
    const STEP_EPSILON: f32 = 0.03;

    let mut traveled = 0.0_f32;
    for _ in 0..MAX_PIERCE_HITS {
        let remaining = max_distance - traveled;
        if remaining <= STEP_EPSILON {
            break;
        }
        let origin = ray_origin + *ray_dir * traveled;
        let hit = spatial_query.cast_ray(origin, ray_dir, remaining, false, filter)?;

        let total_dist = traveled + hit.distance;
        let hit_point = ray_origin + *ray_dir * total_dist;

        let is_above_cutaway = hit_point.y > max_y;
        let is_backface = ray_dir.dot(hit.normal) > 0.0;
        let is_ceiling = hit.normal.y < -0.25;

        if !is_above_cutaway && !is_backface && !is_ceiling {
            return Some((total_dist, hit.normal));
        }

        traveled = total_dist + STEP_EPSILON;
    }

    None
}

/// Exact analytical ray-vs-vertical-capsule test (cylinder segment + end spheres) on `[0, max_dist]`.
fn ray_hits_vertical_capsule(
    ray_origin: Vec3,
    ray_dir: Vec3,
    max_dist: f32,
    capsule_center: Vec3,
    radius: f32,
) -> Option<f32> {
    let half_cyl = CHARACTER_CYLINDER_LENGTH * 0.5;
    let r_sq = radius * radius;
    let mut best: Option<f32> = None;

    // 1. Infinite vertical cylinder around (capsule_center.x, capsule_center.z) clipped to cylinder Y span.
    let ox = ray_origin.x - capsule_center.x;
    let oz = ray_origin.z - capsule_center.z;
    let a = ray_dir.x * ray_dir.x + ray_dir.z * ray_dir.z;
    let b = 2.0 * (ox * ray_dir.x + oz * ray_dir.z);
    let c = ox * ox + oz * oz - r_sq;
    if a > 1e-8 {
        let disc = b * b - 4.0 * a * c;
        if disc >= 0.0 {
            let sqrt_d = disc.sqrt();
            for t in [(-b - sqrt_d) / (2.0 * a), (-b + sqrt_d) / (2.0 * a)] {
                if (0.0..=max_dist).contains(&t) {
                    let hit_y = ray_origin.y + ray_dir.y * t;
                    if (hit_y - capsule_center.y).abs() <= half_cyl {
                        best = Some(best.map_or(t, |p| p.min(t)));
                    }
                }
            }
        }
    }

    // 2. Top & bottom hemisphere caps (also catches starting inside the capsule cleanly).
    for cap_y in [capsule_center.y - half_cyl, capsule_center.y + half_cyl] {
        let cap = Vec3::new(capsule_center.x, cap_y, capsule_center.z);
        let oc = ray_origin - cap;
        if oc.length_squared() <= r_sq {
            return Some(0.0);
        }
        let b_s = oc.dot(ray_dir);
        let c_s = oc.length_squared() - r_sq;
        let disc = b_s * b_s - c_s;
        if disc >= 0.0 {
            let t = -b_s - disc.sqrt();
            if (0.0..=max_dist).contains(&t) {
                best = Some(best.map_or(t, |p| p.min(t)));
            }
        }
    }

    // Also handle ray starting inside cylinder core.
    if ox * ox + oz * oz <= r_sq && (ray_origin.y - capsule_center.y).abs() <= half_cyl {
        return Some(0.0);
    }

    best
}
