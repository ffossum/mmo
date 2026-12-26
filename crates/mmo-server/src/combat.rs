use std::collections::HashMap;

use bevy::prelude::*;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use mmo_protocol::{
    AUTO_ATTACK_DAMAGE, AUTO_ATTACK_INTERVAL_TICKS, AUTO_ATTACK_RANGE, AbilityId, ActionError,
    ActionErrorKind, ActiveCast, COMBAT_DROP_TICKS, CancelCastRequest, CastState, CharacterState,
    CombatChannel, CombatCooldowns, CombatEvent, CombatEventKind, CombatVitals, CurrentTarget,
    EntityId, FACING_HALF_ANGLE_RAD, Faction, GCD_TICKS, NPC_RESPAWN_TICKS, NetEntityId,
    PLAYER_RESPAWN_TICKS, SetTargetRequest, ToggleAutoAttackRequest, UnitFaction,
    UseAbilityRequest,
};
use mmo_sim::{
    CasterSnapshot, SimTick, SpatialQuery, TargetSnapshot, has_line_of_sight, horizontal_distance,
    is_facing_target, validate_ability_start, validate_cast_completion, world_static_filter,
};

use crate::npcs::{NpcAiState, NpcBrain};

/// Regen ticks every 0.5 s (`15` simulation ticks at 30 Hz) to avoid mutating vitals every tick.
const REGEN_INTERVAL_TICKS: u16 = 15;
const OOC_HP_REGEN_PER_HALF_SEC: u32 = 8;
const OOC_MANA_REGEN_PER_HALF_SEC: u32 = 8;
const IC_MANA_REGEN_PER_HALF_SEC: u32 = 2;

/// Server-only per-unit combat timing & respawn metadata (never replicated).
#[derive(Component, Debug, Clone, Copy)]
pub struct ServerCombatState {
    pub last_combat_tick: u64,
    pub respawn_at_tick: Option<u64>,
    pub auto_attack_cooldown_ticks: u16,
    pub regen_accum_ticks: u16,
    pub spawn_position: Vec3,
    pub spawn_yaw: f32,
}

impl ServerCombatState {
    #[must_use]
    pub const fn new(spawn_position: Vec3, spawn_yaw: f32) -> Self {
        Self {
            last_combat_tick: 0,
            respawn_at_tick: None,
            auto_attack_cooldown_ticks: 0,
            regen_accum_ticks: 0,
            spawn_position,
            spawn_yaw,
        }
    }
}

#[derive(Clone, Copy)]
struct UnitRow {
    ecs_entity: Entity,
    entity_id: EntityId,
    owner_link: Option<Entity>,
    position: Vec3,
    yaw: f32,
    faction: Faction,
    vitals: CombatVitals,
    target: Option<EntityId>,
    cast: Option<ActiveCast>,
    cooldowns: CombatCooldowns,
}

impl UnitRow {
    fn as_caster(&self) -> CasterSnapshot {
        CasterSnapshot {
            entity_id: self.entity_id,
            position: self.position,
            yaw: self.yaw,
            faction: self.faction,
            vitals: self.vitals,
            cooldowns: self.cooldowns,
            is_casting: self.cast.is_some(),
        }
    }

    fn as_target(&self) -> TargetSnapshot {
        TargetSnapshot {
            entity_id: self.entity_id,
            position: self.position,
            faction: self.faction,
            alive: self.vitals.alive,
        }
    }
}

type UnitCombatQueryItem<'a> = (
    Entity,
    &'a NetEntityId,
    Option<&'a ControlledBy>,
    &'a mut CharacterState,
    &'a mut Transform,
    &'a UnitFaction,
    &'a mut CombatVitals,
    &'a mut CurrentTarget,
    &'a mut CastState,
    Option<&'a mut CombatCooldowns>,
    &'a mut ServerCombatState,
    Option<&'a mut NpcBrain>,
);

/// Queued client combat intents drained every `Update` frame from `lightyear`'s
/// `MessageReceiver`s (before `Last` clears them) and executed deterministically at 30 Hz
/// inside `FixedUpdate` (`SimSet::PostStep`).
#[derive(Resource, Debug, Default)]
pub(crate) struct IncomingCombatCommands {
    pub commands: Vec<(Entity, IncomingCombatCommand)>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum IncomingCombatCommand {
    CancelCast,
    SetTarget(SetTargetRequest),
    ToggleAutoAttack(ToggleAutoAttackRequest),
    UseAbility(UseAbilityRequest),
}

/// Drains reliable `CombatChannel` messages every `Update` frame into `IncomingCombatCommands`
/// so no message is ever lost between 30 Hz `FixedUpdate` ticks when `lightyear` clears
/// `MessageReceiver` buffers in `Last`.
///
/// Separate queries are required because `lightyear 0.31` attaches each `MessageReceiver<M>`
/// lazily when the first message of type `M` arrives on a link.
pub(crate) fn drain_client_combat_messages(
    mut queue: ResMut<IncomingCombatCommands>,
    mut cancel_rxs: Query<(Entity, &mut MessageReceiver<CancelCastRequest>), With<LinkOf>>,
    mut target_rxs: Query<(Entity, &mut MessageReceiver<SetTargetRequest>), With<LinkOf>>,
    mut auto_rxs: Query<(Entity, &mut MessageReceiver<ToggleAutoAttackRequest>), With<LinkOf>>,
    mut ability_rxs: Query<(Entity, &mut MessageReceiver<UseAbilityRequest>), With<LinkOf>>,
) {
    for (link_entity, mut rx) in &mut cancel_rxs {
        for _ in rx.receive() {
            queue
                .commands
                .push((link_entity, IncomingCombatCommand::CancelCast));
        }
    }
    for (link_entity, mut rx) in &mut target_rxs {
        for req in rx.receive() {
            queue
                .commands
                .push((link_entity, IncomingCombatCommand::SetTarget(req)));
        }
    }
    for (link_entity, mut rx) in &mut auto_rxs {
        for req in rx.receive() {
            queue
                .commands
                .push((link_entity, IncomingCombatCommand::ToggleAutoAttack(req)));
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

/// Main server-authoritative 30 Hz combat resolution system executed in `SimSet::PostStep`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn process_combat_tick(
    sim_tick: Res<SimTick>,
    spatial_query: SpatialQuery,
    mut incoming: ResMut<IncomingCombatCommands>,
    mut error_senders: Query<&mut MessageSender<ActionError>, With<LinkOf>>,
    mut event_senders: Query<&mut MessageSender<CombatEvent>, (With<LinkOf>, With<Connected>)>,
    mut units: Query<UnitCombatQueryItem<'_>>,
) {
    let now = sim_tick.0;
    let now_raw = now.raw();
    let los_filter = world_static_filter();

    // 1. Step per-unit cooldowns & swing timers cleanly (using set_if_neq for zero idle traffic).
    for (_, _, _, _, _, _, _, _, _, cooldowns, mut server_state, npc_brain) in &mut units {
        if let Some(mut cd) = cooldowns {
            let stepped = cd.stepped();
            cd.set_if_neq(stepped);
        }
        server_state.auto_attack_cooldown_ticks =
            server_state.auto_attack_cooldown_ticks.saturating_sub(1);
        if let Some(mut brain) = npc_brain {
            brain.swing_cooldown_ticks = brain.swing_cooldown_ticks.saturating_sub(1);
        }
    }

    // 2. Build a fast read-only snapshot indexed by EntityId + link_entity -> EntityId.
    let mut snapshot_by_id: HashMap<EntityId, UnitRow> = HashMap::new();
    let mut player_id_by_link: HashMap<Entity, EntityId> = HashMap::new();
    for (
        ecs_entity,
        net_id,
        controlled_by,
        char_state,
        _,
        faction,
        vitals,
        target,
        cast,
        cooldowns,
        _,
        _,
    ) in &units
    {
        let owner_link = controlled_by.map(|c| c.owner);
        if let Some(link) = owner_link {
            player_id_by_link.insert(link, net_id.0);
        }
        snapshot_by_id.insert(
            net_id.0,
            UnitRow {
                ecs_entity,
                entity_id: net_id.0,
                owner_link,
                position: char_state.position,
                yaw: char_state.yaw,
                faction: faction.0,
                vitals: *vitals,
                target: target.0,
                cast: cast.0,
                cooldowns: cooldowns.copied().unwrap_or_default(),
            },
        );
    }

    let mut pending_errors: Vec<(Entity, ActionErrorKind)> = Vec::new();
    let mut pending_events: Vec<CombatEventKind> = Vec::new();

    // 3. Process queued client combat commands received since the previous fixed tick.
    for (link_entity, cmd) in incoming.commands.drain(..) {
        let Some(&player_id) = player_id_by_link.get(&link_entity) else {
            continue;
        };

        match cmd {
            IncomingCombatCommand::CancelCast => {
                if let Some(row) = snapshot_by_id.get_mut(&player_id)
                    && let Some(active) = row.cast.take()
                {
                    if let Ok((_, _, _, _, _, _, _, _, mut cast, _, _, _)) =
                        units.get_mut(row.ecs_entity)
                    {
                        cast.set_if_neq(CastState(None));
                    }
                    pending_errors.push((link_entity, ActionErrorKind::Cancelled));
                    pending_events.push(CombatEventKind::CastInterrupted {
                        caster: player_id,
                        ability: active.ability,
                    });
                }
            }
            IncomingCombatCommand::SetTarget(req) => {
                let valid_target = req.target_id.filter(|id| snapshot_by_id.contains_key(id));
                let Some(row_copy) = snapshot_by_id.get(&player_id).copied() else {
                    continue;
                };
                let keep_auto = valid_target
                    .and_then(|id| snapshot_by_id.get(&id))
                    .is_some_and(|t| row_copy.faction.is_hostile_to(t.faction) && t.alive());

                if let Some(row) = snapshot_by_id.get_mut(&player_id) {
                    row.target = valid_target;
                    if let Ok((_, _, _, _, _, _, _, mut curr_target, _, cooldowns, _, _)) =
                        units.get_mut(row.ecs_entity)
                    {
                        curr_target.set_if_neq(CurrentTarget(valid_target));
                        // Clearing or switching to a non-hostile target turns off auto-attack.
                        if !keep_auto && let Some(mut cd) = cooldowns {
                            let mut next_cd = *cd;
                            next_cd.auto_attack_active = false;
                            cd.set_if_neq(next_cd);
                            row.cooldowns = next_cd;
                        }
                    }
                }
            }
            IncomingCombatCommand::ToggleAutoAttack(req) => {
                let Some(&row) = snapshot_by_id.get(&player_id) else {
                    continue;
                };
                if !row.vitals.alive {
                    pending_errors.push((link_entity, ActionErrorKind::CasterDead));
                    continue;
                }
                let enable = if req.enabled {
                    row.target
                        .and_then(|id| snapshot_by_id.get(&id))
                        .is_some_and(|t| row.faction.is_hostile_to(t.faction) && t.alive())
                } else {
                    false
                };
                if let Ok((_, _, _, _, _, _, _, _, _, Some(mut cd), _, _)) =
                    units.get_mut(row.ecs_entity)
                {
                    let mut next_cd = *cd;
                    next_cd.auto_attack_active = enable;
                    cd.set_if_neq(next_cd);
                    if let Some(r) = snapshot_by_id.get_mut(&player_id) {
                        r.cooldowns = next_cd;
                    }
                }
            }
            IncomingCombatCommand::UseAbility(req) => {
                let Some(&caster_row) = snapshot_by_id.get(&player_id) else {
                    continue;
                };
                let explicit_id = req.target_id.or(caster_row.target);
                let explicit_target = explicit_id
                    .and_then(|id| snapshot_by_id.get(&id))
                    .map(UnitRow::as_target);

                let spec = req.ability.spec();
                let caster_snap = caster_row.as_caster();
                let validation = validate_ability_start(
                    req.ability,
                    &caster_snap,
                    explicit_target.as_ref(),
                    || {
                        explicit_target.is_none_or(|t| {
                            has_line_of_sight(
                                caster_row.position,
                                t.position,
                                &spatial_query,
                                &los_filter,
                            )
                        })
                    },
                );

                match validation {
                    Err(reason) => {
                        pending_errors.push((link_entity, reason));
                    }
                    Ok(resolved_target_id) => {
                        // Start GCD & optional auto-attack immediately on cast/use start (Classic WoW).
                        if let Ok((_, _, _, _, _, _, _, _, mut cast_comp, Some(mut cd), _, _)) =
                            units.get_mut(caster_row.ecs_entity)
                        {
                            let mut next_cd = *cd;
                            if spec.triggers_gcd {
                                next_cd.gcd_remaining_ticks = GCD_TICKS;
                            }
                            if spec.enables_auto_attack {
                                next_cd.auto_attack_active = true;
                            }
                            if spec.is_casted() {
                                let active = ActiveCast {
                                    ability: req.ability,
                                    target_id: resolved_target_id,
                                    elapsed_ticks: 0,
                                    total_ticks: spec.cast_ticks,
                                };
                                cast_comp.set_if_neq(CastState(Some(active)));
                                if let Some(r) = snapshot_by_id.get_mut(&player_id) {
                                    r.cast = Some(active);
                                }
                            } else if spec.cooldown_ticks > 0 {
                                next_cd.ability_remaining_ticks[req.ability.index()] =
                                    spec.cooldown_ticks;
                            }
                            cd.set_if_neq(next_cd);
                            if let Some(r) = snapshot_by_id.get_mut(&player_id) {
                                r.cooldowns = next_cd;
                            }
                        }

                        if !spec.is_casted() {
                            execute_ability_effect(
                                req.ability,
                                player_id,
                                resolved_target_id,
                                now_raw,
                                &mut snapshot_by_id,
                                &mut units,
                                &mut pending_events,
                            );
                        }
                    }
                }
            }
        }
    }

    // 4. Advance active casts (movement is allowed at slowed backpedal speed; only death or
    // explicit CancelCastRequest interrupts an active cast).
    let active_casters: Vec<EntityId> = snapshot_by_id
        .values()
        .filter(|r| r.cast.is_some())
        .map(|r| r.entity_id)
        .collect();

    for caster_id in active_casters {
        let Some(&caster_row) = snapshot_by_id.get(&caster_id) else {
            continue;
        };
        let Some(mut active) = caster_row.cast else {
            continue;
        };

        if !caster_row.vitals.alive {
            if let Ok((_, _, _, _, _, _, _, _, mut cast_comp, _, _, _)) =
                units.get_mut(caster_row.ecs_entity)
            {
                cast_comp.set_if_neq(CastState(None));
            }
            if let Some(r) = snapshot_by_id.get_mut(&caster_id) {
                r.cast = None;
            }
            if let Some(link) = caster_row.owner_link {
                pending_errors.push((link, ActionErrorKind::CasterDead));
            }
            pending_events.push(CombatEventKind::CastInterrupted {
                caster: caster_id,
                ability: active.ability,
            });
            continue;
        }

        active.elapsed_ticks = active.elapsed_ticks.saturating_add(1);
        if active.elapsed_ticks < active.total_ticks {
            if let Ok((_, _, _, _, _, _, _, _, mut cast_comp, _, _, _)) =
                units.get_mut(caster_row.ecs_entity)
            {
                cast_comp.set_if_neq(CastState(Some(active)));
            }
            if let Some(r) = snapshot_by_id.get_mut(&caster_id) {
                r.cast = Some(active);
            }
            continue;
        }

        // Cast reached completion: clear cast bar and re-validate range/facing/LoS/mana.
        if let Ok((_, _, _, _, _, _, _, _, mut cast_comp, _, _, _)) =
            units.get_mut(caster_row.ecs_entity)
        {
            cast_comp.set_if_neq(CastState(None));
        }
        if let Some(r) = snapshot_by_id.get_mut(&caster_id) {
            r.cast = None;
        }

        let target_snap = active
            .target_id
            .and_then(|id| snapshot_by_id.get(&id))
            .map(UnitRow::as_target);
        let caster_snap = caster_row.as_caster();
        let completion =
            validate_cast_completion(active.ability, &caster_snap, target_snap.as_ref(), || {
                target_snap.is_none_or(|t| {
                    has_line_of_sight(caster_row.position, t.position, &spatial_query, &los_filter)
                })
            });

        match completion {
            Err(reason) => {
                if let Some(link) = caster_row.owner_link {
                    pending_errors.push((link, reason));
                }
            }
            Ok(resolved_target) => {
                let spec = active.ability.spec();
                if spec.cooldown_ticks > 0
                    && let Ok((_, _, _, _, _, _, _, _, _, Some(mut cd), _, _)) =
                        units.get_mut(caster_row.ecs_entity)
                {
                    let mut next_cd = *cd;
                    next_cd.ability_remaining_ticks[active.ability.index()] = spec.cooldown_ticks;
                    cd.set_if_neq(next_cd);
                }
                execute_ability_effect(
                    active.ability,
                    caster_id,
                    resolved_target,
                    now_raw,
                    &mut snapshot_by_id,
                    &mut units,
                    &mut pending_events,
                );
            }
        }
    }

    // 5. Resolve melee auto-attacks for players and chasing hostile NPCs.
    let all_ids: Vec<EntityId> = snapshot_by_id.keys().copied().collect();
    for attacker_id in all_ids {
        let Some(&attacker) = snapshot_by_id.get(&attacker_id) else {
            continue;
        };
        if !attacker.vitals.alive || attacker.cast.is_some() {
            continue;
        }

        if attacker.faction == Faction::Player {
            if !attacker.cooldowns.auto_attack_active {
                continue;
            }
            let Some(target_id) = attacker.target else {
                continue;
            };
            let Some(&target) = snapshot_by_id.get(&target_id) else {
                continue;
            };
            if !target.alive() || !attacker.faction.is_hostile_to(target.faction) {
                if let Ok((_, _, _, _, _, _, _, _, _, Some(mut cd), _, _)) =
                    units.get_mut(attacker.ecs_entity)
                {
                    let mut next_cd = *cd;
                    next_cd.auto_attack_active = false;
                    cd.set_if_neq(next_cd);
                }
                continue;
            }

            let swing_ready = units
                .get(attacker.ecs_entity)
                .map(|u| u.10.auto_attack_cooldown_ticks == 0)
                .unwrap_or(false);
            if !swing_ready {
                continue;
            }

            if horizontal_distance(attacker.position, target.position) <= AUTO_ATTACK_RANGE
                && is_facing_target(
                    attacker.position,
                    attacker.yaw,
                    target.position,
                    FACING_HALF_ANGLE_RAD,
                )
            {
                if let Ok((_, _, _, _, _, _, _, _, _, _, mut srv, _)) =
                    units.get_mut(attacker.ecs_entity)
                {
                    srv.auto_attack_cooldown_ticks = AUTO_ATTACK_INTERVAL_TICKS;
                    srv.last_combat_tick = now_raw;
                }
                mark_unit_in_combat(attacker.ecs_entity, now_raw, &mut units);
                apply_damage(
                    attacker_id,
                    target_id,
                    AUTO_ATTACK_DAMAGE,
                    None,
                    now_raw,
                    &mut snapshot_by_id,
                    &mut units,
                    &mut pending_events,
                );
            }
        } else if attacker.faction == Faction::HostileNpc {
            let npc_attack = units.get(attacker.ecs_entity).ok().and_then(|u| {
                let brain = u.11.as_ref()?;
                match brain.state {
                    NpcAiState::Chasing(tid) if brain.swing_cooldown_ticks == 0 => Some((
                        tid,
                        brain.attack_range,
                        brain.attack_damage,
                        brain.attack_interval_ticks,
                    )),
                    _ => None,
                }
            });

            let Some((target_id, range, damage, interval)) = npc_attack else {
                continue;
            };
            let Some(&target) = snapshot_by_id.get(&target_id) else {
                continue;
            };
            if !target.alive() {
                continue;
            }
            if horizontal_distance(attacker.position, target.position) <= range {
                if let Ok((_, _, _, _, _, _, _, _, _, _, mut srv, Some(mut brain))) =
                    units.get_mut(attacker.ecs_entity)
                {
                    brain.swing_cooldown_ticks = interval;
                    srv.last_combat_tick = now_raw;
                }
                apply_damage(
                    attacker_id,
                    target_id,
                    damage,
                    None,
                    now_raw,
                    &mut snapshot_by_id,
                    &mut units,
                    &mut pending_events,
                );
            }
        }
    }

    // 6. Combat timeout, regeneration ticks, and respawns.
    for (
        _,
        net_id,
        _,
        mut char_state,
        mut transform,
        faction,
        mut vitals,
        mut current_target,
        mut cast_comp,
        cooldowns,
        mut server_state,
        npc_brain,
    ) in &mut units
    {
        if !vitals.alive {
            if let Some(respawn_at) = server_state.respawn_at_tick
                && now_raw >= respawn_at
            {
                server_state.respawn_at_tick = None;
                let restored = CombatVitals::new_full(vitals.max_hp, vitals.max_mana);
                vitals.set_if_neq(restored);
                current_target.set_if_neq(CurrentTarget(None));
                cast_comp.set_if_neq(CastState(None));
                if let Some(mut cd) = cooldowns {
                    cd.set_if_neq(CombatCooldowns::default());
                }
                if let Some(mut brain) = npc_brain {
                    brain.state = NpcAiState::Idle;
                    brain.swing_cooldown_ticks = 0;
                }
                let respawn_state = CharacterState {
                    position: server_state.spawn_position,
                    velocity: Vec3::ZERO,
                    yaw: server_state.spawn_yaw,
                    grounded: true,
                };
                if char_state.set_if_neq(respawn_state) {
                    transform.translation = respawn_state.position;
                    transform.rotation = Quat::from_rotation_y(respawn_state.yaw);
                }
                pending_events.push(CombatEventKind::UnitRespawned { unit: net_id.0 });
            }
            continue;
        }

        // Drop combat flag after COMBAT_DROP_TICKS of inactivity (unless NPC is actively chasing).
        let npc_chasing = npc_brain
            .as_ref()
            .is_some_and(|b| matches!(b.state, NpcAiState::Chasing(_)));
        if vitals.in_combat
            && !npc_chasing
            && now_raw.saturating_sub(server_state.last_combat_tick) >= u64::from(COMBAT_DROP_TICKS)
        {
            let mut next_vitals = *vitals;
            next_vitals.in_combat = false;
            if faction.0 == Faction::TrainingDummy {
                next_vitals.hp = next_vitals.max_hp;
            }
            vitals.set_if_neq(next_vitals);
        }

        // Periodic HP & Mana regen for players and idle training dummy.
        if faction.0 == Faction::Player
            && (vitals.hp < vitals.max_hp || vitals.mana < vitals.max_mana)
        {
            server_state.regen_accum_ticks = server_state.regen_accum_ticks.saturating_add(1);
            if server_state.regen_accum_ticks >= REGEN_INTERVAL_TICKS {
                server_state.regen_accum_ticks = 0;
                let mut next_vitals = *vitals;
                if next_vitals.in_combat {
                    next_vitals.mana =
                        (next_vitals.mana + IC_MANA_REGEN_PER_HALF_SEC).min(next_vitals.max_mana);
                } else {
                    next_vitals.hp =
                        (next_vitals.hp + OOC_HP_REGEN_PER_HALF_SEC).min(next_vitals.max_hp);
                    next_vitals.mana =
                        (next_vitals.mana + OOC_MANA_REGEN_PER_HALF_SEC).min(next_vitals.max_mana);
                }
                vitals.set_if_neq(next_vitals);
            }
        } else {
            server_state.regen_accum_ticks = 0;
        }
    }

    // 7. Dispatch targeted ActionErrors and broadcast CombatEvents.
    for (link_entity, reason) in pending_errors {
        if let Ok(mut sender) = error_senders.get_mut(link_entity) {
            sender.send::<CombatChannel>(ActionError { reason });
        }
    }

    if !pending_events.is_empty() {
        for kind in pending_events {
            let event = CombatEvent { tick: now, kind };
            for mut sender in &mut event_senders {
                sender.send::<CombatChannel>(event);
            }
        }
    }
}

impl UnitRow {
    fn alive(&self) -> bool {
        self.vitals.alive
    }
}

fn mark_unit_in_combat(
    ecs_entity: Entity,
    now_raw: u64,
    units: &mut Query<UnitCombatQueryItem<'_>>,
) {
    if let Ok((_, _, _, _, _, _, mut vitals, _, _, _, mut srv, _)) = units.get_mut(ecs_entity) {
        srv.last_combat_tick = now_raw;
        if !vitals.in_combat {
            let mut next = *vitals;
            next.in_combat = true;
            vitals.set_if_neq(next);
        }
    }
}

fn execute_ability_effect(
    ability: AbilityId,
    caster_id: EntityId,
    resolved_target: Option<EntityId>,
    now_raw: u64,
    snapshot_by_id: &mut HashMap<EntityId, UnitRow>,
    units: &mut Query<UnitCombatQueryItem<'_>>,
    pending_events: &mut Vec<CombatEventKind>,
) {
    let spec = ability.spec();
    let Some(&caster_row) = snapshot_by_id.get(&caster_id) else {
        return;
    };

    // Deduct mana on caster.
    if spec.mana_cost > 0
        && let Ok((_, _, _, _, _, _, mut vitals, _, _, _, _, _)) =
            units.get_mut(caster_row.ecs_entity)
    {
        let mut next = *vitals;
        next.mana = next.mana.saturating_sub(spec.mana_cost);
        vitals.set_if_neq(next);
        if let Some(r) = snapshot_by_id.get_mut(&caster_id) {
            r.vitals = next;
        }
    }

    if spec.is_heal {
        let Some(target_id) = resolved_target else {
            return;
        };
        let Some(&target_row) = snapshot_by_id.get(&target_id) else {
            return;
        };
        if !target_row.vitals.alive {
            return;
        }
        if let Ok((_, _, _, _, _, _, mut vitals, _, _, _, _, _)) =
            units.get_mut(target_row.ecs_entity)
        {
            let before = vitals.hp;
            let mut next = *vitals;
            next.hp = (next.hp + spec.amount).min(next.max_hp);
            let healed = next.hp.saturating_sub(before);
            vitals.set_if_neq(next);
            if let Some(r) = snapshot_by_id.get_mut(&target_id) {
                r.vitals = next;
            }
            pending_events.push(CombatEventKind::AbilityHit {
                caster: caster_id,
                target: target_id,
                ability,
                amount: healed.max(1),
                is_heal: true,
            });
        }
        return;
    }

    if spec.is_self_aoe() {
        let targets: Vec<EntityId> = snapshot_by_id
            .values()
            .filter(|t| {
                t.entity_id != caster_id
                    && t.vitals.alive
                    && caster_row.faction.is_hostile_to(t.faction)
                    && horizontal_distance(caster_row.position, t.position) <= spec.aoe_radius
            })
            .map(|t| t.entity_id)
            .collect();

        if !targets.is_empty() {
            mark_unit_in_combat(caster_row.ecs_entity, now_raw, units);
        } else {
            // Still emit an AbilityHit on self with amount 0 so clients render the Arcane Nova ring VFX!
            pending_events.push(CombatEventKind::AbilityHit {
                caster: caster_id,
                target: caster_id,
                ability,
                amount: 0,
                is_heal: false,
            });
        }

        for tid in targets {
            apply_damage(
                caster_id,
                tid,
                spec.amount,
                Some(ability),
                now_raw,
                snapshot_by_id,
                units,
                pending_events,
            );
        }
        return;
    }

    if let Some(target_id) = resolved_target {
        mark_unit_in_combat(caster_row.ecs_entity, now_raw, units);
        apply_damage(
            caster_id,
            target_id,
            spec.amount,
            Some(ability),
            now_raw,
            snapshot_by_id,
            units,
            pending_events,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_damage(
    attacker_id: EntityId,
    target_id: EntityId,
    damage: u32,
    ability: Option<AbilityId>,
    now_raw: u64,
    snapshot_by_id: &mut HashMap<EntityId, UnitRow>,
    units: &mut Query<UnitCombatQueryItem<'_>>,
    pending_events: &mut Vec<CombatEventKind>,
) {
    let Some(&target_row) = snapshot_by_id.get(&target_id) else {
        return;
    };
    if !target_row.vitals.alive {
        return;
    }

    let mut died = false;
    if let Ok((
        _,
        _,
        _,
        _,
        _,
        faction,
        mut vitals,
        _,
        mut cast_comp,
        cooldowns,
        mut srv,
        npc_brain,
    )) = units.get_mut(target_row.ecs_entity)
    {
        srv.last_combat_tick = now_raw;
        let mut next = *vitals;
        next.in_combat = true;

        // Training dummy stays alive at >= 1 HP so players can practice rotations uninterrupted.
        if faction.0 == Faction::TrainingDummy {
            next.hp = next.hp.saturating_sub(damage).max(1);
        } else {
            next.hp = next.hp.saturating_sub(damage);
            if next.hp == 0 {
                next.alive = false;
                next.in_combat = false;
                died = true;
                let delay = if faction.0 == Faction::Player {
                    PLAYER_RESPAWN_TICKS
                } else {
                    NPC_RESPAWN_TICKS
                };
                srv.respawn_at_tick = Some(now_raw + u64::from(delay));
                cast_comp.set_if_neq(CastState(None));
                if let Some(mut cd) = cooldowns {
                    let mut next_cd = *cd;
                    next_cd.auto_attack_active = false;
                    cd.set_if_neq(next_cd);
                }
            }
        }
        vitals.set_if_neq(next);

        if let Some(mut brain) = npc_brain {
            if died {
                brain.state = NpcAiState::Idle;
            } else {
                brain.aggro_on(attacker_id);
            }
        }

        if let Some(r) = snapshot_by_id.get_mut(&target_id) {
            r.vitals = next;
            if died {
                r.cast = None;
            }
        }
    }

    match ability {
        Some(ab) => pending_events.push(CombatEventKind::AbilityHit {
            caster: attacker_id,
            target: target_id,
            ability: ab,
            amount: damage,
            is_heal: false,
        }),
        None => pending_events.push(CombatEventKind::AutoAttackHit {
            attacker: attacker_id,
            target: target_id,
            amount: damage,
        }),
    }

    if died {
        pending_events.push(CombatEventKind::UnitDied {
            unit: target_id,
            killer: Some(attacker_id),
        });
    }
}
