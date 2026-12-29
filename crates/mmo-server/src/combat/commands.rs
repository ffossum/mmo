use bevy::ecs::query::QueryData;
use bevy::prelude::*;
use lightyear::prelude::MessageReceiver;
use lightyear::prelude::server::LinkOf;
use mmo_protocol::{
    ActionErrorKind, ActiveCast, CancelCastRequest, CastState, CharacterState, CombatCooldowns,
    CombatEventKind, CombatVitals, GCD_TICKS, INPUT_BUFFER_TICKS, NetEntityId,
    UpdateCastAimRequest, UseAbilityRequest,
};
use mmo_sim::validate_ability_start;

use super::casting::should_buffer_ability;
use super::{
    AbilityExecution, CombatSpatialIndex, IncomingCombatCommand, IncomingCombatCommands,
    OutboundActionError, OutboundCombatEvent, ServerCombatState,
};

#[derive(QueryData)]
#[query_data(mutable)]
pub(super) struct CommandUnitQuery {
    pub entity: Entity,
    pub net_id: &'static NetEntityId,
    pub state: &'static CharacterState,
    pub vitals: &'static mut CombatVitals,
    pub cast: &'static mut CastState,
    pub cooldowns: Option<&'static mut CombatCooldowns>,
    pub server_state: &'static mut ServerCombatState,
}

/// Drains reliable `CombatChannel` messages every `Update` frame into `IncomingCombatCommands`.
/// Separate queries are required because `lightyear 0.31` attaches each `MessageReceiver<M>`
/// lazily when the first payload of type `M` arrives on a link.
pub(super) fn drain_client_combat_messages(
    mut queue: ResMut<IncomingCombatCommands>,
    mut cancel_rxs: Query<(Entity, &mut MessageReceiver<CancelCastRequest>), With<LinkOf>>,
    mut aim_rxs: Query<(Entity, &mut MessageReceiver<UpdateCastAimRequest>), With<LinkOf>>,
    mut ability_rxs: Query<(Entity, &mut MessageReceiver<UseAbilityRequest>), With<LinkOf>>,
) {
    for (link_entity, mut rx) in &mut cancel_rxs {
        for _ in rx.receive() {
            queue
                .commands
                .push((link_entity, IncomingCombatCommand::CancelCast));
        }
    }
    for (link_entity, mut rx) in &mut aim_rxs {
        for req in rx.receive() {
            queue
                .commands
                .push((link_entity, IncomingCombatCommand::UpdateCastAim(req)));
        }
    }
    for (link_entity, mut rx) in &mut ability_rxs {
        for req in rx.receive() {
            queue
                .commands
                .push((link_entity, IncomingCombatCommand::UseAbility(req)));
        }
    }
}

/// Handles queued client `CancelCast`, `UpdateCastAim`, and `UseAbility` requests at 30 Hz.
pub(super) fn process_incoming_commands(
    index: Res<CombatSpatialIndex>,
    mut incoming: ResMut<IncomingCombatCommands>,
    mut units: Query<CommandUnitQuery>,
    mut exec_writer: MessageWriter<AbilityExecution>,
    mut err_writer: MessageWriter<OutboundActionError>,
    mut ev_writer: MessageWriter<OutboundCombatEvent>,
) {
    for (link_entity, cmd) in incoming.commands.drain(..) {
        let Some(&unit_entity) = index.entity_by_link.get(&link_entity) else {
            continue;
        };
        let Ok(mut unit) = units.get_mut(unit_entity) else {
            continue;
        };

        match cmd {
            IncomingCombatCommand::CancelCast => {
                unit.server_state.buffered_ability = None;
                if let Some(active) = unit.cast.0 {
                    unit.cast.set_if_neq(CastState(None));
                    err_writer.write(OutboundActionError {
                        link: link_entity,
                        reason: ActionErrorKind::Cancelled,
                    });
                    ev_writer.write(OutboundCombatEvent(CombatEventKind::CastInterrupted {
                        caster: unit.net_id.0,
                        ability: active.ability,
                    }));
                }
            }
            IncomingCombatCommand::UpdateCastAim(req) => {
                let sanitized = req.aim.sanitized(unit.state.position);
                if let Some(mut active) = unit.cast.0 {
                    active.aim = sanitized;
                    unit.cast.set_if_neq(CastState(Some(active)));
                    if let Some((ref mut buf_req, _)) = unit.server_state.buffered_ability {
                        buf_req.aim = sanitized;
                    }
                }
            }
            IncomingCombatCommand::UseAbility(req) => {
                let cooldowns = unit.cooldowns.as_deref().copied().unwrap_or_default();
                match validate_ability_start(
                    req.ability,
                    *unit.vitals,
                    cooldowns,
                    unit.cast.0.is_some(),
                ) {
                    Ok(()) => {
                        unit.server_state.buffered_ability = None;
                        start_validated_ability(&mut unit, req, &mut exec_writer);
                    }
                    Err(reason) => {
                        if should_buffer_ability(req.ability, *unit.vitals, cooldowns, unit.cast.0)
                        {
                            unit.server_state.buffered_ability = Some((req, INPUT_BUFFER_TICKS));
                        } else {
                            err_writer.write(OutboundActionError {
                                link: link_entity,
                                reason,
                            });
                        }
                    }
                }
            }
        }
    }
}

/// Fires buffered abilities on the exact tick their GCD, cooldown, or preceding cast finishes.
pub(super) fn drain_input_buffers(
    mut units: Query<CommandUnitQuery>,
    mut exec_writer: MessageWriter<AbilityExecution>,
) {
    for mut unit in &mut units {
        let Some((req, ttl)) = unit.server_state.buffered_ability else {
            continue;
        };
        let cooldowns = unit.cooldowns.as_deref().copied().unwrap_or_default();
        if validate_ability_start(req.ability, *unit.vitals, cooldowns, unit.cast.0.is_some())
            .is_ok()
        {
            unit.server_state.buffered_ability = None;
            start_validated_ability(&mut unit, req, &mut exec_writer);
        } else {
            let next_ttl = ttl.saturating_sub(1);
            if next_ttl == 0 || !unit.vitals.alive {
                unit.server_state.buffered_ability = None;
            } else {
                unit.server_state.buffered_ability = Some((req, next_ttl));
            }
        }
    }
}

fn start_validated_ability(
    unit: &mut CommandUnitQueryItem<'_, '_>,
    req: UseAbilityRequest,
    exec_writer: &mut MessageWriter<AbilityExecution>,
) {
    let sanitized_aim = req.aim.sanitized(unit.state.position);
    let spec = req.ability.spec();

    if let Some(ref mut cd) = unit.cooldowns {
        let mut next_cd = **cd;
        if spec.triggers_gcd {
            next_cd.gcd_remaining_ticks = GCD_TICKS;
        }
        if !spec.is_casted() && spec.cooldown_ticks > 0 {
            next_cd.ability_remaining_ticks[req.ability.index()] = spec.cooldown_ticks;
        }
        cd.set_if_neq(next_cd);
    }

    if spec.is_casted() {
        let active = ActiveCast {
            ability: req.ability,
            aim: sanitized_aim,
            elapsed_ticks: 0,
            total_ticks: spec.cast_ticks,
        };
        unit.cast.set_if_neq(CastState(Some(active)));
    } else {
        if spec.mana_cost > 0 {
            let mut next = *unit.vitals;
            next.mana = next.mana.saturating_sub(spec.mana_cost);
            unit.vitals.set_if_neq(next);
        }
        exec_writer.write(AbilityExecution {
            caster_entity: unit.entity,
            caster_id: unit.net_id.0,
            ability: req.ability,
            aim: sanitized_aim,
        });
    }
}
