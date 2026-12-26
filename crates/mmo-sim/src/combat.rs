use avian3d::prelude::*;
use bevy::prelude::*;
use mmo_protocol::{
    AbilityId, ActionErrorKind, CombatCooldowns, CombatVitals, EntityId, FACING_HALF_ANGLE_RAD,
    Faction,
};

/// Eye/chest vertical offset above capsule center used for line-of-sight raycasts.
const LOS_EYE_OFFSET_Y: f32 = 0.35;
/// Half-angle of the preferred front cone when cycling targets with Tab (`65°` each side).
const TAB_FRONT_CONE_HALF_ANGLE_RAD: f32 = 65.0_f32.to_radians();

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

/// Returns `true` when `target_pos` lies within `max_half_angle_rad` of the caster's facing direction.
/// Very close overlapping units (`< 0.15m`) always count as facing to avoid melee hitbox frustration.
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

/// Checks unobstructed line-of-sight between two capsule centers against static world geometry.
#[must_use]
pub fn has_line_of_sight(
    from_center: Vec3,
    to_center: Vec3,
    spatial_query: &SpatialQuery,
    filter: &SpatialQueryFilter,
) -> bool {
    let start = from_center + Vec3::Y * LOS_EYE_OFFSET_Y;
    let end = to_center + Vec3::Y * LOS_EYE_OFFSET_Y;
    let delta = end - start;
    let dist = delta.length();
    if dist < 0.25 {
        return true;
    }
    let Ok(dir) = Dir3::new(delta / dist) else {
        return true;
    };
    let check_dist = (dist - 0.15).max(0.05);
    spatial_query
        .cast_ray(start, dir, check_dist, true, filter)
        .is_none()
}

/// Lightweight candidate snapshot for Classic WoW Tab-targeting.
#[derive(Debug, Clone, Copy)]
pub struct TabTargetCandidate {
    pub entity_id: EntityId,
    pub position: Vec3,
    pub faction: Faction,
    pub alive: bool,
}

/// Classic WoW–style Tab-target selector:
/// 1. Filters to alive hostile units within `max_range`.
/// 2. Prefers units inside the viewer's front cone (`65°` half-angle), falling back to 360° if none.
/// 3. Sorts nearest-first (tie-broken by `EntityId`) and cycles cleanly past `current_target`.
#[must_use]
pub fn select_next_tab_target(
    viewer_pos: Vec3,
    viewer_yaw: f32,
    viewer_faction: Faction,
    current_target: Option<EntityId>,
    candidates: &[TabTargetCandidate],
    max_range: f32,
) -> Option<EntityId> {
    let mut front: Vec<(f32, EntityId)> = Vec::new();
    let mut all: Vec<(f32, EntityId)> = Vec::new();

    for c in candidates {
        if !c.alive || !viewer_faction.is_hostile_to(c.faction) {
            continue;
        }
        let dist = horizontal_distance(viewer_pos, c.position);
        if dist > max_range {
            continue;
        }
        all.push((dist, c.entity_id));
        if is_facing_target(
            viewer_pos,
            viewer_yaw,
            c.position,
            TAB_FRONT_CONE_HALF_ANGLE_RAD,
        ) {
            front.push((dist, c.entity_id));
        }
    }

    let pool = if !front.is_empty() {
        &mut front
    } else {
        &mut all
    };

    if pool.is_empty() {
        return None;
    }

    pool.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.raw().cmp(&b.1.raw())));

    if let Some(curr) = current_target
        && let Some(pos) = pool.iter().position(|(_, id)| *id == curr)
    {
        return Some(pool[(pos + 1) % pool.len()].1);
    }

    Some(pool[0].1)
}

/// Read-only snapshot of a casting unit for pure combat rule validation.
#[derive(Debug, Clone, Copy)]
pub struct CasterSnapshot {
    pub entity_id: EntityId,
    pub position: Vec3,
    pub yaw: f32,
    pub faction: Faction,
    pub vitals: CombatVitals,
    pub cooldowns: CombatCooldowns,
    pub is_casting: bool,
}

/// Read-only snapshot of a targeted unit for pure combat rule validation.
#[derive(Debug, Clone, Copy)]
pub struct TargetSnapshot {
    pub entity_id: EntityId,
    pub position: Vec3,
    pub faction: Faction,
    pub alive: bool,
}

/// Resolves the effective target entity ID for `ability`, implementing Classic WoW auto-self-cast
/// for friendly heals when no friendly target is selected.
pub fn resolve_ability_target(
    ability: AbilityId,
    caster: &CasterSnapshot,
    explicit_target: Option<&TargetSnapshot>,
) -> Result<Option<EntityId>, ActionErrorKind> {
    let spec = ability.spec();
    if spec.is_self_aoe() {
        return Ok(None);
    }
    if spec.is_heal {
        return match explicit_target {
            Some(t) if caster.faction.is_friendly_to(t.faction) && t.alive => Ok(Some(t.entity_id)),
            _ => Ok(Some(caster.entity_id)),
        };
    }

    let Some(target) = explicit_target else {
        return Err(ActionErrorKind::NoTarget);
    };
    if target.entity_id == caster.entity_id || !caster.faction.is_hostile_to(target.faction) {
        return Err(ActionErrorKind::InvalidTarget);
    }
    if !target.alive {
        return Err(ActionErrorKind::TargetDead);
    }
    Ok(Some(target.entity_id))
}

/// Validates whether `caster` may initiate `ability` right now.
/// `has_los` is evaluated lazily only when all cheaper checks pass and the ability requires LoS.
pub fn validate_ability_start(
    ability: AbilityId,
    caster: &CasterSnapshot,
    explicit_target: Option<&TargetSnapshot>,
    has_los: impl FnOnce() -> bool,
) -> Result<Option<EntityId>, ActionErrorKind> {
    let spec = ability.spec();
    if !caster.vitals.alive {
        return Err(ActionErrorKind::CasterDead);
    }
    if caster.is_casting {
        return Err(ActionErrorKind::AlreadyCasting);
    }
    if spec.triggers_gcd && caster.cooldowns.gcd_remaining_ticks > 0 {
        return Err(ActionErrorKind::OnGcd);
    }
    if caster.cooldowns.remaining_for(ability) > 0 {
        return Err(ActionErrorKind::OnCooldown);
    }
    if caster.vitals.mana < spec.mana_cost {
        return Err(ActionErrorKind::NotEnoughMana);
    }

    let resolved = resolve_ability_target(ability, caster, explicit_target)?;
    // Casted spells automatically turn the caster to face the target during the cast
    // (unless overridden by RMB), so facing is enforced at completion rather than cast start.
    validate_target_geometry(
        ability,
        caster,
        resolved,
        explicit_target,
        !spec.is_casted(),
        has_los,
    )?;
    Ok(resolved)
}

/// Re-validates target, mana, range, facing, and LoS when a casted spell reaches completion.
pub fn validate_cast_completion(
    ability: AbilityId,
    caster: &CasterSnapshot,
    target: Option<&TargetSnapshot>,
    has_los: impl FnOnce() -> bool,
) -> Result<Option<EntityId>, ActionErrorKind> {
    let spec = ability.spec();
    if !caster.vitals.alive {
        return Err(ActionErrorKind::CasterDead);
    }
    if caster.vitals.mana < spec.mana_cost {
        return Err(ActionErrorKind::NotEnoughMana);
    }
    let resolved = resolve_ability_target(ability, caster, target)?;
    validate_target_geometry(ability, caster, resolved, target, true, has_los)?;
    Ok(resolved)
}

fn validate_target_geometry(
    ability: AbilityId,
    caster: &CasterSnapshot,
    resolved_target_id: Option<EntityId>,
    explicit_target: Option<&TargetSnapshot>,
    check_facing: bool,
    has_los: impl FnOnce() -> bool,
) -> Result<(), ActionErrorKind> {
    let spec = ability.spec();
    let Some(target_id) = resolved_target_id else {
        return Ok(());
    };
    // Self-target (e.g. auto-self-cast Lesser Heal) always passes range, facing, and LoS.
    if target_id == caster.entity_id {
        return Ok(());
    }
    let Some(target) = explicit_target.filter(|t| t.entity_id == target_id) else {
        return Err(ActionErrorKind::NoTarget);
    };
    if !target.alive {
        return Err(ActionErrorKind::TargetDead);
    }
    if horizontal_distance(caster.position, target.position) > spec.range {
        return Err(ActionErrorKind::OutOfRange);
    }
    if check_facing
        && spec.requires_facing
        && !is_facing_target(
            caster.position,
            caster.yaw,
            target.position,
            FACING_HALF_ANGLE_RAD,
        )
    {
        return Err(ActionErrorKind::NotFacing);
    }
    if spec.requires_los && !has_los() {
        return Err(ActionErrorKind::OutOfLineOfSight);
    }
    Ok(())
}
