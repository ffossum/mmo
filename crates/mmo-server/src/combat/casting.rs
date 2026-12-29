use bevy::ecs::query::QueryData;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use lightyear::prelude::*;
use mmo_protocol::{
    AbilityDelivery, AbilityId, ActionErrorKind, ActiveCast, CastState, CharacterState,
    CombatCooldowns, CombatEventKind, CombatVitals, INPUT_BUFFER_TICKS,
    MELEE_CLEAVE_HALF_ANGLE_RAD, NetEntityId, ProjectileState, UnitFaction,
};
use mmo_sim::{
    PROJECTILE_MUZZLE_OFFSET_Y, SpatialQuery, UnitHitbox, clamp_ground_aim_point,
    resolve_ground_aoe_hits, resolve_melee_cleave_hits, validate_cast_completion,
    world_static_filter,
};

use crate::npcs::NpcBrain;

use super::{
    AbilityExecution, CombatSpatialIndex, DamageIntent, HealIntent, OutboundActionError,
    OutboundCombatEvent, ServerCombatState, ServerProjectile,
};

/// Returns `true` when an ability rejected for `OnGcd`, `AlreadyCasting`, or `OnCooldown`
/// will become ready within `INPUT_BUFFER_TICKS` (and caster is alive with enough mana).
#[must_use]
pub fn should_buffer_ability(
    ability: AbilityId,
    vitals: CombatVitals,
    cooldowns: CombatCooldowns,
    cast: Option<ActiveCast>,
) -> bool {
    let spec = ability.spec();
    if !vitals.alive || vitals.mana < spec.mana_cost {
        return false;
    }
    let cast_rem = cast.map_or(0, |c| c.total_ticks.saturating_sub(c.elapsed_ticks));
    let gcd_rem = if spec.triggers_gcd {
        cooldowns.gcd_remaining_ticks
    } else {
        0
    };
    let cd_rem = cooldowns.remaining_for(ability);
    let max_wait = cast_rem.max(gcd_rem).max(cd_rem);
    max_wait > 0 && max_wait <= INPUT_BUFFER_TICKS
}

/// Steps per-unit cooldowns and NPC swing timers with `set_if_neq` idle suppression.
pub(super) fn step_cooldowns_and_swing_timers(
    mut cooldowns: Query<&mut CombatCooldowns>,
    mut brains: Query<&mut NpcBrain>,
) {
    for mut cd in &mut cooldowns {
        let stepped = cd.stepped();
        cd.set_if_neq(stepped);
    }
    for mut brain in &mut brains {
        brain.swing_cooldown_ticks = brain.swing_cooldown_ticks.saturating_sub(1);
    }
}

#[derive(QueryData)]
pub(super) struct CombatIndexUnitQuery {
    pub entity: Entity,
    pub net_id: &'static NetEntityId,
    pub controlled_by: Option<&'static ControlledBy>,
    pub state: &'static CharacterState,
    pub faction: &'static UnitFaction,
    pub vitals: &'static CombatVitals,
}

/// Rebuilds the lightweight `CombatSpatialIndex` once per fixed tick before combat resolution.
pub(super) fn rebuild_combat_index(
    mut index: ResMut<CombatSpatialIndex>,
    units: Query<CombatIndexUnitQuery>,
) {
    index.entity_by_id.clear();
    index.entity_by_link.clear();
    index.hitboxes.clear();

    for unit in &units {
        index.entity_by_id.insert(unit.net_id.0, unit.entity);
        if let Some(ctrl) = unit.controlled_by {
            index.entity_by_link.insert(ctrl.owner, unit.entity);
        }
        index.hitboxes.push(UnitHitbox {
            entity_id: unit.net_id.0,
            position: unit.state.position,
            faction: unit.faction.0,
            alive: unit.vitals.alive,
        });
    }
}

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct ActiveCastQuery {
    pub entity: Entity,
    pub net_id: &'static NetEntityId,
    pub controlled_by: Option<&'static ControlledBy>,
    pub vitals: &'static mut CombatVitals,
    pub cast: &'static mut CastState,
    pub cooldowns: Option<&'static mut CombatCooldowns>,
    pub server_state: &'static mut ServerCombatState,
}

/// Advances active casts (moveable at 65% speed; only death or `CancelCast` interrupts).
pub(super) fn advance_active_casts(
    mut units: Query<ActiveCastQuery>,
    mut exec_writer: MessageWriter<AbilityExecution>,
    mut err_writer: MessageWriter<OutboundActionError>,
    mut ev_writer: MessageWriter<OutboundCombatEvent>,
) {
    for mut unit in &mut units {
        let Some(mut active) = unit.cast.0 else {
            continue;
        };

        if !unit.vitals.alive {
            unit.cast.set_if_neq(CastState(None));
            unit.server_state.buffered_ability = None;
            if let Some(ctrl) = unit.controlled_by {
                err_writer.write(OutboundActionError {
                    link: ctrl.owner,
                    reason: ActionErrorKind::CasterDead,
                });
            }
            ev_writer.write(OutboundCombatEvent(CombatEventKind::CastInterrupted {
                caster: unit.net_id.0,
                ability: active.ability,
            }));
            continue;
        }

        active.elapsed_ticks = active.elapsed_ticks.saturating_add(1);
        if active.elapsed_ticks < active.total_ticks {
            unit.cast.set_if_neq(CastState(Some(active)));
            continue;
        }

        // Cast complete -> clear cast bar, validate completion, apply cooldown/mana, and release!
        unit.cast.set_if_neq(CastState(None));
        match validate_cast_completion(active.ability, *unit.vitals) {
            Err(reason) => {
                if let Some(ctrl) = unit.controlled_by {
                    err_writer.write(OutboundActionError {
                        link: ctrl.owner,
                        reason,
                    });
                }
            }
            Ok(()) => {
                let spec = active.ability.spec();
                if spec.cooldown_ticks > 0
                    && let Some(mut cd) = unit.cooldowns
                {
                    let mut next_cd = *cd;
                    next_cd.ability_remaining_ticks[active.ability.index()] = spec.cooldown_ticks;
                    cd.set_if_neq(next_cd);
                }
                if spec.mana_cost > 0 {
                    let mut next_vitals = *unit.vitals;
                    next_vitals.mana = next_vitals.mana.saturating_sub(spec.mana_cost);
                    unit.vitals.set_if_neq(next_vitals);
                }
                exec_writer.write(AbilityExecution {
                    caster_entity: unit.entity,
                    caster_id: unit.net_id.0,
                    ability: active.ability,
                    aim: active.aim,
                });
            }
        }
    }
}

#[derive(SystemParam)]
pub(super) struct AbilityEffectWriters<'w> {
    damage: MessageWriter<'w, DamageIntent>,
    heal: MessageWriter<'w, HealIntent>,
    events: MessageWriter<'w, OutboundCombatEvent>,
}

/// Executes all instant abilities and completed casts triggered during the current tick.
pub(super) fn execute_triggered_abilities(
    mut commands: Commands,
    index: Res<CombatSpatialIndex>,
    spatial_query: SpatialQuery,
    casters: Query<(&CharacterState, &UnitFaction)>,
    mut executions: MessageReader<AbilityExecution>,
    mut out: AbilityEffectWriters<'_>,
) {
    let world_filter = world_static_filter();

    for exec in executions.read() {
        let Ok((caster_state, caster_faction)) = casters.get(exec.caster_entity) else {
            continue;
        };
        let spec = exec.ability.spec();

        match spec.delivery {
            AbilityDelivery::MeleeCleave => {
                out.events
                    .write(OutboundCombatEvent(CombatEventKind::MeleeCleave {
                        caster: exec.caster_id,
                        origin: caster_state.position,
                        yaw: exec.aim.yaw,
                        range: spec.range,
                    }));
                let hits = resolve_melee_cleave_hits(
                    caster_state.position,
                    exec.aim.yaw,
                    spec.range,
                    MELEE_CLEAVE_HALF_ANGLE_RAD,
                    exec.caster_id,
                    caster_faction.0,
                    &index.hitboxes,
                );
                for target in hits {
                    out.damage.write(DamageIntent {
                        attacker: exec.caster_id,
                        target,
                        amount: spec.amount,
                        ability: Some(exec.ability),
                    });
                }
            }
            AbilityDelivery::Projectile => {
                let spawn_pos = caster_state.position + Vec3::Y * PROJECTILE_MUZZLE_OFFSET_Y;
                let velocity = exec.aim.direction * spec.projectile_speed;
                commands.spawn((
                    ProjectileState {
                        ability: exec.ability,
                        owner_id: exec.caster_id,
                        position: spawn_pos,
                        velocity,
                    },
                    ServerProjectile {
                        ability: exec.ability,
                        owner_id: exec.caster_id,
                        owner_faction: caster_faction.0,
                        hit_radius: spec.radius,
                        damage: spec.amount,
                        remaining_distance: spec.range,
                    },
                    Transform::from_translation(spawn_pos),
                    Replicate::to_clients(NetworkTarget::All),
                    InterpolationTarget::to_clients(NetworkTarget::All),
                ));
            }
            AbilityDelivery::GroundAoe => {
                let center = clamp_ground_aim_point(
                    caster_state.position,
                    exec.aim.ground_point,
                    spec.range,
                    &spatial_query,
                    &world_filter,
                );
                out.events
                    .write(OutboundCombatEvent(CombatEventKind::GroundAoeBurst {
                        caster: exec.caster_id,
                        ability: exec.ability,
                        center,
                        radius: spec.radius,
                        is_heal: spec.is_heal,
                    }));
                let hits = resolve_ground_aoe_hits(
                    center,
                    spec.radius,
                    spec.is_heal,
                    exec.caster_id,
                    caster_faction.0,
                    &index.hitboxes,
                );
                if spec.is_heal {
                    for target in hits {
                        out.heal.write(HealIntent {
                            caster: exec.caster_id,
                            target,
                            amount: spec.amount,
                            ability: exec.ability,
                        });
                    }
                } else {
                    for target in hits {
                        out.damage.write(DamageIntent {
                            attacker: exec.caster_id,
                            target,
                            amount: spec.amount,
                            ability: Some(exec.ability),
                        });
                    }
                }
            }
        }
    }
}
