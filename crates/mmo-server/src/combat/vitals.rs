use bevy::ecs::query::QueryData;
use bevy::prelude::*;
use lightyear::prelude::server::LinkOf;
use lightyear::prelude::{Connected, MessageSender};
use mmo_protocol::{
    ActionError, COMBAT_DROP_TICKS, CastState, CharacterState, CombatChannel, CombatCooldowns,
    CombatEvent, CombatEventKind, CombatVitals, EnemyTelegraph, Faction, NPC_RESPAWN_TICKS,
    NetEntityId, PLAYER_RESPAWN_TICKS, UnitFaction,
};
use mmo_sim::SimTick;

use crate::npcs::{NpcAiState, NpcBrain};

use super::{
    CombatSpatialIndex, DamageIntent, HealIntent, OutboundActionError, OutboundCombatEvent,
    ServerCombatState,
};

/// Regen ticks every 0.5 s (`15` simulation ticks at 30 Hz) to avoid mutating vitals every tick.
const REGEN_INTERVAL_TICKS: u16 = 15;
const OOC_HP_REGEN_PER_HALF_SEC: u32 = 8;
const OOC_MANA_REGEN_PER_HALF_SEC: u32 = 8;
const IC_MANA_REGEN_PER_HALF_SEC: u32 = 2;

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct VitalsEffectQuery {
    pub faction: &'static UnitFaction,
    pub vitals: &'static mut CombatVitals,
    pub cast: &'static mut CastState,
    pub telegraph: Option<&'static mut EnemyTelegraph>,
    pub server_state: &'static mut ServerCombatState,
    pub npc_brain: Option<&'static mut NpcBrain>,
}

/// Single authoritative place applying damage, combat tagging, NPC aggro, death, and healing.
pub(super) fn apply_damage_and_healing(
    sim_tick: Res<SimTick>,
    index: Res<CombatSpatialIndex>,
    mut units: Query<VitalsEffectQuery>,
    mut damage_reader: MessageReader<DamageIntent>,
    mut heal_reader: MessageReader<HealIntent>,
    mut ev_writer: MessageWriter<OutboundCombatEvent>,
) {
    let now_raw = sim_tick.0.raw();

    for dmg in damage_reader.read() {
        let Some(&target_entity) = index.entity_by_id.get(&dmg.target) else {
            continue;
        };

        let mut dealt = false;
        let mut died = false;

        if let Ok(mut target) = units.get_mut(target_entity) {
            if !target.vitals.alive {
                continue;
            }
            dealt = true;
            target.server_state.last_combat_tick = now_raw;

            let mut next = *target.vitals;
            next.in_combat = true;

            if target.faction.0 == Faction::TrainingDummy {
                next.hp = next.hp.saturating_sub(dmg.amount).max(1);
            } else {
                next.hp = next.hp.saturating_sub(dmg.amount);
                if next.hp == 0 {
                    next.alive = false;
                    next.in_combat = false;
                    died = true;
                    let delay = if target.faction.0 == Faction::Player {
                        PLAYER_RESPAWN_TICKS
                    } else {
                        NPC_RESPAWN_TICKS
                    };
                    target.server_state.respawn_at_tick = Some(now_raw + u64::from(delay));
                    target.server_state.buffered_ability = None;
                    target.cast.set_if_neq(CastState(None));
                    if let Some(mut tel) = target.telegraph {
                        tel.set_if_neq(EnemyTelegraph(None));
                    }
                }
            }
            target.vitals.set_if_neq(next);

            if let Some(mut brain) = target.npc_brain {
                if died {
                    brain.state = NpcAiState::Idle;
                    brain.los_lost_ticks = 0;
                } else {
                    brain.aggro_on(dmg.attacker);
                }
            }
        }

        if !dealt {
            continue;
        }

        // Tag the attacker as in-combat when their damage lands.
        if let Some(&attacker_entity) = index.entity_by_id.get(&dmg.attacker)
            && attacker_entity != target_entity
            && let Ok(mut attacker) = units.get_mut(attacker_entity)
            && attacker.vitals.alive
        {
            attacker.server_state.last_combat_tick = now_raw;
            if !attacker.vitals.in_combat {
                let mut next = *attacker.vitals;
                next.in_combat = true;
                attacker.vitals.set_if_neq(next);
            }
        }

        let kind = match dmg.ability {
            Some(ability) => CombatEventKind::AbilityHit {
                caster: dmg.attacker,
                target: dmg.target,
                ability,
                amount: dmg.amount,
                is_heal: false,
            },
            None => CombatEventKind::NpcMeleeHit {
                attacker: dmg.attacker,
                target: dmg.target,
                amount: dmg.amount,
            },
        };
        ev_writer.write(OutboundCombatEvent(kind));

        if died {
            ev_writer.write(OutboundCombatEvent(CombatEventKind::UnitDied {
                unit: dmg.target,
                killer: Some(dmg.attacker),
            }));
        }
    }

    for heal in heal_reader.read() {
        let Some(&target_entity) = index.entity_by_id.get(&heal.target) else {
            continue;
        };
        let Ok(mut target) = units.get_mut(target_entity) else {
            continue;
        };
        if !target.vitals.alive {
            continue;
        }

        let before = target.vitals.hp;
        let mut next = *target.vitals;
        next.hp = (next.hp + heal.amount).min(next.max_hp);
        let healed = next.hp.saturating_sub(before);
        target.vitals.set_if_neq(next);

        ev_writer.write(OutboundCombatEvent(CombatEventKind::AbilityHit {
            caster: heal.caster,
            target: heal.target,
            ability: heal.ability,
            amount: healed.max(1),
            is_heal: true,
        }));
    }
}

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct LifecycleUnitQuery {
    pub net_id: &'static NetEntityId,
    pub state: &'static mut CharacterState,
    pub transform: &'static mut Transform,
    pub faction: &'static UnitFaction,
    pub vitals: &'static mut CombatVitals,
    pub cast: &'static mut CastState,
    pub telegraph: Option<&'static mut EnemyTelegraph>,
    pub cooldowns: Option<&'static mut CombatCooldowns>,
    pub server_state: &'static mut ServerCombatState,
    pub npc_brain: Option<&'static mut NpcBrain>,
}

/// Handles unit respawns, out-of-combat timeouts, Training Dummy resets, and player regeneration.
pub(super) fn step_combat_drop_regen_and_respawns(
    sim_tick: Res<SimTick>,
    mut units: Query<LifecycleUnitQuery>,
    mut ev_writer: MessageWriter<OutboundCombatEvent>,
) {
    let now_raw = sim_tick.0.raw();

    for mut unit in &mut units {
        if !unit.vitals.alive {
            if let Some(respawn_at) = unit.server_state.respawn_at_tick
                && now_raw >= respawn_at
            {
                unit.server_state.respawn_at_tick = None;
                unit.server_state.buffered_ability = None;
                unit.vitals.set_if_neq(CombatVitals::new_full(
                    unit.vitals.max_hp,
                    unit.vitals.max_mana,
                ));
                unit.cast.set_if_neq(CastState(None));
                if let Some(mut tel) = unit.telegraph {
                    tel.set_if_neq(EnemyTelegraph(None));
                }
                if let Some(mut cd) = unit.cooldowns {
                    cd.set_if_neq(CombatCooldowns::default());
                }
                if let Some(mut brain) = unit.npc_brain {
                    brain.state = NpcAiState::Idle;
                    brain.swing_cooldown_ticks = 0;
                    brain.los_lost_ticks = 0;
                }
                let respawn_state = CharacterState {
                    position: unit.server_state.spawn_position,
                    velocity: Vec3::ZERO,
                    yaw: unit.server_state.spawn_yaw,
                    grounded: true,
                    standing_on: None,
                    transport_local_pos: Vec3::ZERO,
                    transport_local_yaw: 0.0,
                };
                if unit.state.set_if_neq(respawn_state) {
                    unit.transform.translation = respawn_state.position;
                    unit.transform.rotation = Quat::from_rotation_y(respawn_state.yaw);
                }
                ev_writer.write(OutboundCombatEvent(CombatEventKind::UnitRespawned {
                    unit: unit.net_id.0,
                }));
            }
            continue;
        }

        let npc_chasing = unit
            .npc_brain
            .as_ref()
            .is_some_and(|b| matches!(b.state, NpcAiState::Chasing(_)));
        if unit.vitals.in_combat
            && !npc_chasing
            && now_raw.saturating_sub(unit.server_state.last_combat_tick)
                >= u64::from(COMBAT_DROP_TICKS)
        {
            let mut next = *unit.vitals;
            next.in_combat = false;
            if unit.faction.0 == Faction::TrainingDummy {
                next.hp = next.max_hp;
            }
            unit.vitals.set_if_neq(next);
        }

        if unit.faction.0 == Faction::Player
            && (unit.vitals.hp < unit.vitals.max_hp || unit.vitals.mana < unit.vitals.max_mana)
        {
            unit.server_state.regen_accum_ticks =
                unit.server_state.regen_accum_ticks.saturating_add(1);
            if unit.server_state.regen_accum_ticks >= REGEN_INTERVAL_TICKS {
                unit.server_state.regen_accum_ticks = 0;
                let mut next = *unit.vitals;
                if next.in_combat {
                    next.mana = (next.mana + IC_MANA_REGEN_PER_HALF_SEC).min(next.max_mana);
                } else {
                    next.hp = (next.hp + OOC_HP_REGEN_PER_HALF_SEC).min(next.max_hp);
                    next.mana = (next.mana + OOC_MANA_REGEN_PER_HALF_SEC).min(next.max_mana);
                }
                unit.vitals.set_if_neq(next);
            }
        } else {
            unit.server_state.regen_accum_ticks = 0;
        }
    }
}

/// Flushes targeted `ActionError`s and broadcast `CombatEvent`s over `CombatChannel`.
pub(super) fn dispatch_combat_network_messages(
    sim_tick: Res<SimTick>,
    mut err_reader: MessageReader<OutboundActionError>,
    mut ev_reader: MessageReader<OutboundCombatEvent>,
    mut error_senders: Query<&mut MessageSender<ActionError>, With<LinkOf>>,
    mut event_senders: Query<&mut MessageSender<CombatEvent>, (With<LinkOf>, With<Connected>)>,
) {
    let now = sim_tick.0;

    for err in err_reader.read() {
        if let Ok(mut sender) = error_senders.get_mut(err.link) {
            sender.send::<CombatChannel>(ActionError { reason: err.reason });
        }
    }

    for OutboundCombatEvent(kind) in ev_reader.read() {
        let event = CombatEvent {
            tick: now,
            kind: *kind,
        };
        for mut sender in &mut event_senders {
            sender.send::<CombatChannel>(event);
        }
    }
}
