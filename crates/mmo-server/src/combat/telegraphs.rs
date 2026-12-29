use bevy::ecs::query::QueryData;
use bevy::prelude::*;
use mmo_protocol::{
    AbilityId, ActiveTelegraph, CharacterState, CombatEventKind, CombatVitals, EnemyTelegraph,
    Faction, NetEntityId, TelegraphShape, UnitFaction,
};
use mmo_sim::{
    SimTick, SpatialQuery, has_line_of_sight, horizontal_distance, resolve_telegraph_hits,
    world_static_filter, yaw_toward,
};

use crate::npcs::{NpcAiState, NpcBrain};

use super::{CombatSpatialIndex, DamageIntent, OutboundCombatEvent, ServerCombatState};

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct TelegraphNpcQuery {
    pub net_id: &'static NetEntityId,
    pub state: &'static CharacterState,
    pub faction: &'static UnitFaction,
    pub vitals: &'static CombatVitals,
    pub telegraph: &'static mut EnemyTelegraph,
    pub server_state: &'static mut ServerCombatState,
    pub brain: &'static mut NpcBrain,
}

/// Starts, advances, and resolves telegraphed hostile NPC attacks with 3D LoS validation.
pub(super) fn step_npc_telegraphs(
    sim_tick: Res<SimTick>,
    index: Res<CombatSpatialIndex>,
    spatial_query: SpatialQuery,
    targets: Query<(&CharacterState, &CombatVitals), Without<NpcBrain>>,
    mut npcs: Query<TelegraphNpcQuery>,
    mut dmg_writer: MessageWriter<DamageIntent>,
    mut ev_writer: MessageWriter<OutboundCombatEvent>,
) {
    let now_raw = sim_tick.0.raw();
    let world_filter = world_static_filter();

    for mut npc in &mut npcs {
        if npc.faction.0 != Faction::HostileNpc {
            continue;
        }

        if let Some(mut tel) = npc.telegraph.0 {
            if !npc.vitals.alive || matches!(npc.brain.state, NpcAiState::Evading) {
                npc.telegraph.set_if_neq(EnemyTelegraph(None));
                continue;
            }

            tel.elapsed_ticks = tel.elapsed_ticks.saturating_add(1);
            if tel.elapsed_ticks < tel.total_ticks {
                npc.telegraph.set_if_neq(EnemyTelegraph(Some(tel)));
                continue;
            }

            // Telegraph filled -> clear telegraph and resolve hits strictly inside its locked shape!
            npc.telegraph.set_if_neq(EnemyTelegraph(None));
            npc.server_state.last_combat_tick = now_raw;

            match tel.shape {
                TelegraphShape::Cone { range, .. } => {
                    ev_writer.write(OutboundCombatEvent(CombatEventKind::MeleeCleave {
                        caster: npc.net_id.0,
                        origin: tel.origin,
                        yaw: tel.yaw,
                        range,
                    }));
                }
                TelegraphShape::Circle { radius } => {
                    ev_writer.write(OutboundCombatEvent(CombatEventKind::GroundAoeBurst {
                        caster: npc.net_id.0,
                        ability: AbilityId::ArcaneNova,
                        center: Vec3::new(tel.origin.x, tel.origin.y - 0.85, tel.origin.z),
                        radius,
                        is_heal: false,
                    }));
                }
            }

            let hits =
                resolve_telegraph_hits(&tel, npc.net_id.0, Faction::HostileNpc, &index.hitboxes);
            for target_id in hits {
                let target_has_los = index
                    .entity_by_id
                    .get(&target_id)
                    .and_then(|&ent| targets.get(ent).ok())
                    .is_some_and(|(st, _)| {
                        has_line_of_sight(tel.origin, st.position, &spatial_query, &world_filter)
                    });
                if !target_has_los {
                    continue;
                }
                dmg_writer.write(DamageIntent {
                    attacker: npc.net_id.0,
                    target: target_id,
                    amount: npc.brain.attack_damage,
                    ability: None,
                });
            }
        } else if npc.vitals.alive
            && npc.brain.swing_cooldown_ticks == 0
            && let NpcAiState::Chasing(target_id) = npc.brain.state
            && let Some(&target_entity) = index.entity_by_id.get(&target_id)
            && let Ok((target_state, target_vitals)) = targets.get(target_entity)
            && target_vitals.alive
            && horizontal_distance(npc.state.position, target_state.position)
                <= npc.brain.attack_range
            && (npc.state.position.y - target_state.position.y).abs() <= 2.2
            && has_line_of_sight(
                npc.state.position,
                target_state.position,
                &spatial_query,
                &world_filter,
            )
        {
            let aim_yaw =
                yaw_toward(npc.state.position, target_state.position).unwrap_or(npc.state.yaw);
            let active = ActiveTelegraph {
                shape: npc.brain.telegraph_shape,
                origin: npc.state.position,
                yaw: aim_yaw,
                elapsed_ticks: 0,
                total_ticks: npc.brain.windup_ticks.max(1),
            };
            npc.telegraph.set_if_neq(EnemyTelegraph(Some(active)));
            npc.brain.swing_cooldown_ticks = npc
                .brain
                .attack_interval_ticks
                .saturating_add(npc.brain.windup_ticks);
            npc.server_state.last_combat_tick = now_raw;
        }
    }
}
