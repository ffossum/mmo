use std::collections::HashMap;

use bevy::prelude::*;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use mmo_protocol::{
    AbilityDelivery, AbilityId, ActionError, ActionErrorKind, ActiveCast, ActiveTelegraph, AimData,
    COMBAT_DROP_TICKS, CancelCastRequest, CastState, CharacterState, CombatChannel,
    CombatCooldowns, CombatEvent, CombatEventKind, CombatVitals, EnemyTelegraph, EntityId, Faction,
    GCD_TICKS, INPUT_BUFFER_TICKS, MELEE_CLEAVE_HALF_ANGLE_RAD, NPC_RESPAWN_TICKS, NetEntityId,
    PLAYER_RESPAWN_TICKS, ProjectileState, TelegraphShape, UnitFaction, UpdateCastAimRequest,
    UseAbilityRequest,
};
use mmo_sim::{
    PROJECTILE_MUZZLE_OFFSET_Y, ProjectileStepOutcome, SIM_DT, SimTick, SpatialQuery,
    SpatialQueryFilter, UnitHitbox, clamp_ground_aim_point, has_line_of_sight, horizontal_distance,
    resolve_ground_aoe_hits, resolve_melee_cleave_hits, resolve_telegraph_hits,
    step_projectile_segment, validate_ability_start, validate_cast_completion, world_static_filter,
    yaw_toward,
};

use crate::npcs::{NpcAiState, NpcBrain};

/// Regen ticks every 0.5 s (`15` simulation ticks at 30 Hz) to avoid mutating vitals every tick.
const REGEN_INTERVAL_TICKS: u16 = 15;
const OOC_HP_REGEN_PER_HALF_SEC: u32 = 8;
const OOC_MANA_REGEN_PER_HALF_SEC: u32 = 8;
const IC_MANA_REGEN_PER_HALF_SEC: u32 = 2;

/// Server-only per-unit combat timing, input buffer, & respawn metadata (never replicated).
#[derive(Component, Debug, Clone, Copy)]
pub struct ServerCombatState {
    pub last_combat_tick: u64,
    pub respawn_at_tick: Option<u64>,
    pub regen_accum_ticks: u16,
    pub spawn_position: Vec3,
    pub spawn_yaw: f32,
    /// Server-side ability input buffer (queues abilities pressed slightly before GCD/CD/cast ends).
    pub buffered_ability: Option<(UseAbilityRequest, u16)>,
}

impl ServerCombatState {
    #[must_use]
    pub const fn new(spawn_position: Vec3, spawn_yaw: f32) -> Self {
        Self {
            last_combat_tick: 0,
            respawn_at_tick: None,
            regen_accum_ticks: 0,
            spawn_position,
            spawn_yaw,
            buffered_ability: None,
        }
    }
}

/// Server-only authoritative metadata for a flying 3D skillshot projectile.
#[derive(Component, Debug, Clone, Copy)]
pub struct ServerProjectile {
    pub ability: AbilityId,
    pub owner_id: EntityId,
    pub owner_faction: Faction,
    pub hit_radius: f32,
    pub damage: u32,
    pub remaining_distance: f32,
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
    cast: Option<ActiveCast>,
    cooldowns: CombatCooldowns,
}

type UnitCombatQueryItem<'a> = (
    Entity,
    &'a NetEntityId,
    Option<&'a ControlledBy>,
    &'a mut CharacterState,
    &'a mut Transform,
    &'a UnitFaction,
    &'a mut CombatVitals,
    &'a mut CastState,
    Option<&'a mut EnemyTelegraph>,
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
    UpdateCastAim(UpdateCastAimRequest),
    UseAbility(UseAbilityRequest),
}

/// Drains reliable `CombatChannel` messages every `Update` frame into `IncomingCombatCommands`.
/// Separate queries are required because `lightyear 0.31` attaches each `MessageReceiver<M>`
/// lazily when the first payload of type `M` arrives on a link.
pub(crate) fn drain_client_combat_messages(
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

/// Main server-authoritative 30 Hz action-combat, input buffer, telegraph, & projectile loop.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn process_combat_tick(
    mut commands: Commands,
    sim_tick: Res<SimTick>,
    spatial_query: SpatialQuery,
    mut incoming: ResMut<IncomingCombatCommands>,
    mut error_senders: Query<&mut MessageSender<ActionError>, With<LinkOf>>,
    mut event_senders: Query<&mut MessageSender<CombatEvent>, (With<LinkOf>, With<Connected>)>,
    mut units: Query<UnitCombatQueryItem<'_>>,
    mut projectiles: Query<
        (
            Entity,
            &mut ProjectileState,
            &mut ServerProjectile,
            &mut Transform,
        ),
        Without<CharacterState>,
    >,
) {
    let now = sim_tick.0;
    let now_raw = now.raw();
    let world_filter = world_static_filter();

    // 1. Step per-unit cooldowns & NPC swing timers cleanly (zero idle mutations via set_if_neq).
    for (_, _, _, _, _, _, _, _, _, cooldowns, _, npc_brain) in &mut units {
        if let Some(mut cd) = cooldowns {
            let stepped = cd.stepped();
            cd.set_if_neq(stepped);
        }
        if let Some(mut brain) = npc_brain {
            brain.swing_cooldown_ticks = brain.swing_cooldown_ticks.saturating_sub(1);
        }
    }

    // 2. Build fast snapshots indexed by EntityId + hitbox list.
    let mut snapshot_by_id: HashMap<EntityId, UnitRow> = HashMap::new();
    let mut player_id_by_link: HashMap<Entity, EntityId> = HashMap::new();
    let mut hitboxes: Vec<UnitHitbox> = Vec::new();
    for (
        ecs_entity,
        net_id,
        controlled_by,
        char_state,
        _,
        faction,
        vitals,
        cast,
        _,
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
                cast: cast.0,
                cooldowns: cooldowns.copied().unwrap_or_default(),
            },
        );
        hitboxes.push(UnitHitbox {
            entity_id: net_id.0,
            position: char_state.position,
            faction: faction.0,
            alive: vitals.alive,
        });
    }

    let mut pending_errors: Vec<(Entity, ActionErrorKind)> = Vec::new();
    let mut pending_events: Vec<CombatEventKind> = Vec::new();

    // 3. Process queued client aimed combat commands.
    for (link_entity, cmd) in incoming.commands.drain(..) {
        let Some(&player_id) = player_id_by_link.get(&link_entity) else {
            continue;
        };

        match cmd {
            IncomingCombatCommand::CancelCast => {
                if let Some(row) = snapshot_by_id.get_mut(&player_id)
                    && let Ok((_, _, _, _, _, _, _, mut cast, _, _, mut srv, _)) =
                        units.get_mut(row.ecs_entity)
                {
                    srv.buffered_ability = None;
                    if let Some(active) = row.cast.take() {
                        cast.set_if_neq(CastState(None));
                        pending_errors.push((link_entity, ActionErrorKind::Cancelled));
                        pending_events.push(CombatEventKind::CastInterrupted {
                            caster: player_id,
                            ability: active.ability,
                        });
                    }
                }
            }
            IncomingCombatCommand::UpdateCastAim(req) => {
                if let Some(row) = snapshot_by_id.get_mut(&player_id) {
                    let sanitized = req.aim.sanitized(row.position);
                    if let Some(mut active) = row.cast {
                        active.aim = sanitized;
                        row.cast = Some(active);
                        if let Ok((_, _, _, _, _, _, _, mut cast, _, _, mut srv, _)) =
                            units.get_mut(row.ecs_entity)
                        {
                            cast.set_if_neq(CastState(Some(active)));
                            // Keep any buffered follow-up ability aimed at the live cursor too!
                            if let Some((ref mut buf_req, _)) = srv.buffered_ability {
                                buf_req.aim = sanitized;
                            }
                        }
                    }
                }
            }
            IncomingCombatCommand::UseAbility(req) => {
                let Some(&caster_row) = snapshot_by_id.get(&player_id) else {
                    continue;
                };
                match validate_ability_start(
                    req.ability,
                    caster_row.vitals,
                    caster_row.cooldowns,
                    caster_row.cast.is_some(),
                ) {
                    Ok(()) => {
                        if let Ok((_, _, _, _, _, _, _, _, _, _, mut srv, _)) =
                            units.get_mut(caster_row.ecs_entity)
                        {
                            srv.buffered_ability = None;
                        }
                        trigger_ability_now(
                            &mut commands,
                            req,
                            player_id,
                            now_raw,
                            &hitboxes,
                            &spatial_query,
                            &world_filter,
                            &mut snapshot_by_id,
                            &mut units,
                            &mut pending_events,
                        );
                    }
                    Err(reason) => {
                        if should_buffer_ability(
                            req.ability,
                            caster_row.vitals,
                            caster_row.cooldowns,
                            caster_row.cast,
                        ) {
                            if let Ok((_, _, _, _, _, _, _, _, _, _, mut srv, _)) =
                                units.get_mut(caster_row.ecs_entity)
                            {
                                srv.buffered_ability = Some((req, INPUT_BUFFER_TICKS));
                            }
                        } else {
                            pending_errors.push((link_entity, reason));
                        }
                    }
                }
            }
        }
    }

    // 4. Advance active casts (moveable at 65% speed; only death or CancelCast interrupts).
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
            if let Ok((_, _, _, _, _, _, _, mut cast_comp, _, _, mut srv, _)) =
                units.get_mut(caster_row.ecs_entity)
            {
                cast_comp.set_if_neq(CastState(None));
                srv.buffered_ability = None;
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
            if let Ok((_, _, _, _, _, _, _, mut cast_comp, _, _, _, _)) =
                units.get_mut(caster_row.ecs_entity)
            {
                cast_comp.set_if_neq(CastState(Some(active)));
            }
            if let Some(r) = snapshot_by_id.get_mut(&caster_id) {
                r.cast = Some(active);
            }
            continue;
        }

        // Cast complete -> clear cast bar and release aimed skillshot using latest aim.
        if let Ok((_, _, _, _, _, _, _, mut cast_comp, _, _, _, _)) =
            units.get_mut(caster_row.ecs_entity)
        {
            cast_comp.set_if_neq(CastState(None));
        }
        if let Some(r) = snapshot_by_id.get_mut(&caster_id) {
            r.cast = None;
        }

        match validate_cast_completion(active.ability, caster_row.vitals) {
            Err(reason) => {
                if let Some(link) = caster_row.owner_link {
                    pending_errors.push((link, reason));
                }
            }
            Ok(()) => {
                let spec = active.ability.spec();
                if spec.cooldown_ticks > 0
                    && let Ok((_, _, _, _, _, _, _, _, _, Some(mut cd), _, _)) =
                        units.get_mut(caster_row.ecs_entity)
                {
                    let mut next_cd = *cd;
                    next_cd.ability_remaining_ticks[active.ability.index()] = spec.cooldown_ticks;
                    cd.set_if_neq(next_cd);
                    if let Some(r) = snapshot_by_id.get_mut(&caster_id) {
                        r.cooldowns = next_cd;
                    }
                }
                execute_aimed_ability(
                    &mut commands,
                    active.ability,
                    caster_id,
                    active.aim,
                    now_raw,
                    &hitboxes,
                    &spatial_query,
                    &world_filter,
                    &mut snapshot_by_id,
                    &mut units,
                    &mut pending_events,
                );
            }
        }
    }

    // 4b. Drain server-side input buffers: fire buffered abilities the exact tick they become ready.
    let buffered_players: Vec<(EntityId, UseAbilityRequest)> = units
        .iter()
        .filter_map(|(_, net_id, _, _, _, _, _, _, _, _, srv, _)| {
            srv.buffered_ability.map(|(req, _)| (net_id.0, req))
        })
        .collect();

    for (player_id, req) in buffered_players {
        let Some(&caster_row) = snapshot_by_id.get(&player_id) else {
            continue;
        };
        if validate_ability_start(
            req.ability,
            caster_row.vitals,
            caster_row.cooldowns,
            caster_row.cast.is_some(),
        )
        .is_ok()
        {
            if let Ok((_, _, _, _, _, _, _, _, _, _, mut srv, _)) =
                units.get_mut(caster_row.ecs_entity)
            {
                srv.buffered_ability = None;
            }
            trigger_ability_now(
                &mut commands,
                req,
                player_id,
                now_raw,
                &hitboxes,
                &spatial_query,
                &world_filter,
                &mut snapshot_by_id,
                &mut units,
                &mut pending_events,
            );
        } else if let Ok((_, _, _, _, _, _, _, _, _, _, mut srv, _)) =
            units.get_mut(caster_row.ecs_entity)
            && let Some((_, ref mut ttl)) = srv.buffered_ability
        {
            *ttl = ttl.saturating_sub(1);
            if *ttl == 0 || !caster_row.vitals.alive {
                srv.buffered_ability = None;
            }
        }
    }

    // 5. Step all flying server-authoritative 3D projectiles (swept capsule + world collision).
    for (proj_entity, mut proj_state, mut srv_proj, mut proj_tf) in &mut projectiles {
        let outcome = step_projectile_segment(
            proj_state.position,
            proj_state.velocity,
            SIM_DT,
            srv_proj.hit_radius,
            srv_proj.owner_id,
            srv_proj.owner_faction,
            &hitboxes,
            &spatial_query,
            &world_filter,
        );

        match outcome {
            ProjectileStepOutcome::InFlight(next_pos) => {
                let traveled = proj_state.position.distance(next_pos);
                srv_proj.remaining_distance -= traveled;
                if srv_proj.remaining_distance <= 0.0 {
                    commands.entity(proj_entity).despawn();
                } else {
                    proj_state.position = next_pos;
                    proj_tf.translation = next_pos;
                }
            }
            ProjectileStepOutcome::HitWorld(impact_pos) => {
                pending_events.push(CombatEventKind::ProjectileImpact {
                    ability: srv_proj.ability,
                    position: impact_pos,
                });
                commands.entity(proj_entity).despawn();
            }
            ProjectileStepOutcome::HitUnit {
                unit_id,
                impact_pos,
            } => {
                pending_events.push(CombatEventKind::ProjectileImpact {
                    ability: srv_proj.ability,
                    position: impact_pos,
                });
                if let Some(owner_row) = snapshot_by_id.get(&srv_proj.owner_id).copied() {
                    mark_unit_in_combat(owner_row.ecs_entity, now_raw, &mut units);
                }
                apply_damage(
                    srv_proj.owner_id,
                    unit_id,
                    srv_proj.damage,
                    Some(srv_proj.ability),
                    now_raw,
                    &mut snapshot_by_id,
                    &mut units,
                    &mut pending_events,
                );
                commands.entity(proj_entity).despawn();
            }
        }
    }

    // 6. Start & advance telegraphed hostile NPC attacks (players can sidestep out of red zones!).
    let npc_ids: Vec<EntityId> = snapshot_by_id
        .values()
        .filter(|r| r.faction == Faction::HostileNpc)
        .map(|r| r.entity_id)
        .collect();

    for attacker_id in npc_ids {
        let Some(&attacker) = snapshot_by_id.get(&attacker_id) else {
            continue;
        };

        // Read current NPC telegraph + brain state.
        let npc_info = units.get(attacker.ecs_entity).ok().and_then(|u| {
            let brain = u.11.as_ref()?;
            let active_tel = u.8.as_ref().and_then(|t| t.0);
            Some((
                active_tel,
                brain.state,
                brain.swing_cooldown_ticks,
                brain.attack_range,
                brain.attack_damage,
                brain.attack_interval_ticks,
                brain.windup_ticks,
                brain.telegraph_shape,
            ))
        });

        let Some((
            active_tel,
            ai_state,
            swing_cd,
            range,
            damage,
            interval,
            windup_ticks,
            telegraph_shape,
        )) = npc_info
        else {
            continue;
        };

        if let Some(mut tel) = active_tel {
            if !attacker.vitals.alive || matches!(ai_state, NpcAiState::Evading) {
                if let Ok((_, _, _, _, _, _, _, _, Some(mut tel_comp), _, _, _)) =
                    units.get_mut(attacker.ecs_entity)
                {
                    tel_comp.set_if_neq(EnemyTelegraph(None));
                }
                continue;
            }

            tel.elapsed_ticks = tel.elapsed_ticks.saturating_add(1);
            if tel.elapsed_ticks < tel.total_ticks {
                if let Ok((_, _, _, _, _, _, _, _, Some(mut tel_comp), _, _, _)) =
                    units.get_mut(attacker.ecs_entity)
                {
                    tel_comp.set_if_neq(EnemyTelegraph(Some(tel)));
                }
                continue;
            }

            // Telegraph filled -> clear telegraph and resolve hits strictly inside its locked shape!
            if let Ok((_, _, _, _, _, _, _, _, Some(mut tel_comp), _, mut srv, _)) =
                units.get_mut(attacker.ecs_entity)
            {
                tel_comp.set_if_neq(EnemyTelegraph(None));
                srv.last_combat_tick = now_raw;
            }

            match tel.shape {
                TelegraphShape::Cone { range, .. } => {
                    pending_events.push(CombatEventKind::MeleeCleave {
                        caster: attacker_id,
                        origin: tel.origin,
                        yaw: tel.yaw,
                        range,
                    });
                }
                TelegraphShape::Circle { radius } => {
                    pending_events.push(CombatEventKind::GroundAoeBurst {
                        caster: attacker_id,
                        ability: AbilityId::ArcaneNova,
                        center: Vec3::new(tel.origin.x, tel.origin.y - 0.85, tel.origin.z),
                        radius,
                        is_heal: false,
                    });
                }
            }

            let hits = resolve_telegraph_hits(&tel, attacker_id, Faction::HostileNpc, &hitboxes);
            for target_id in hits {
                let target_has_los = snapshot_by_id.get(&target_id).is_some_and(|t| {
                    has_line_of_sight(tel.origin, t.position, &spatial_query, &world_filter)
                });
                if !target_has_los {
                    continue;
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
        } else if attacker.vitals.alive
            && swing_cd == 0
            && let NpcAiState::Chasing(target_id) = ai_state
            && let Some(&target) = snapshot_by_id.get(&target_id)
            && target.vitals.alive
            && horizontal_distance(attacker.position, target.position) <= range
            && (attacker.position.y - target.position.y).abs() <= 2.2
            && has_line_of_sight(
                attacker.position,
                target.position,
                &spatial_query,
                &world_filter,
            )
        {
            // Lock attack origin & facing yaw and begin telegraphed wind-up!
            let aim_yaw = yaw_toward(attacker.position, target.position).unwrap_or(attacker.yaw);
            let active = ActiveTelegraph {
                shape: telegraph_shape,
                origin: attacker.position,
                yaw: aim_yaw,
                elapsed_ticks: 0,
                total_ticks: windup_ticks.max(1),
            };
            if let Ok((_, _, _, _, _, _, _, _, Some(mut tel_comp), _, mut srv, Some(mut brain))) =
                units.get_mut(attacker.ecs_entity)
            {
                tel_comp.set_if_neq(EnemyTelegraph(Some(active)));
                brain.swing_cooldown_ticks = interval.saturating_add(windup_ticks);
                srv.last_combat_tick = now_raw;
            }
        }
    }

    // 7. Combat timeout, regeneration ticks, and respawns.
    for (
        _,
        net_id,
        _,
        mut char_state,
        mut transform,
        faction,
        mut vitals,
        mut cast_comp,
        telegraph_comp,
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
                server_state.buffered_ability = None;
                vitals.set_if_neq(CombatVitals::new_full(vitals.max_hp, vitals.max_mana));
                cast_comp.set_if_neq(CastState(None));
                if let Some(mut tel) = telegraph_comp {
                    tel.set_if_neq(EnemyTelegraph(None));
                }
                if let Some(mut cd) = cooldowns {
                    cd.set_if_neq(CombatCooldowns::default());
                }
                if let Some(mut brain) = npc_brain {
                    brain.state = NpcAiState::Idle;
                    brain.swing_cooldown_ticks = 0;
                    brain.los_lost_ticks = 0;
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

    // 8. Dispatch targeted ActionErrors and broadcast CombatEvents.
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

#[allow(clippy::too_many_arguments)]
fn trigger_ability_now(
    commands: &mut Commands,
    req: UseAbilityRequest,
    player_id: EntityId,
    now_raw: u64,
    hitboxes: &[UnitHitbox],
    spatial_query: &SpatialQuery,
    world_filter: &SpatialQueryFilter,
    snapshot_by_id: &mut HashMap<EntityId, UnitRow>,
    units: &mut Query<UnitCombatQueryItem<'_>>,
    pending_events: &mut Vec<CombatEventKind>,
) {
    let Some(&caster_row) = snapshot_by_id.get(&player_id) else {
        return;
    };
    let sanitized_aim = req.aim.sanitized(caster_row.position);
    let spec = req.ability.spec();

    if let Ok((_, _, _, _, _, _, _, mut cast_comp, _, Some(mut cd), _, _)) =
        units.get_mut(caster_row.ecs_entity)
    {
        let mut next_cd = *cd;
        if spec.triggers_gcd {
            next_cd.gcd_remaining_ticks = GCD_TICKS;
        }
        if spec.is_casted() {
            let active = ActiveCast {
                ability: req.ability,
                aim: sanitized_aim,
                elapsed_ticks: 0,
                total_ticks: spec.cast_ticks,
            };
            cast_comp.set_if_neq(CastState(Some(active)));
            if let Some(r) = snapshot_by_id.get_mut(&player_id) {
                r.cast = Some(active);
            }
        } else if spec.cooldown_ticks > 0 {
            next_cd.ability_remaining_ticks[req.ability.index()] = spec.cooldown_ticks;
        }
        cd.set_if_neq(next_cd);
        if let Some(r) = snapshot_by_id.get_mut(&player_id) {
            r.cooldowns = next_cd;
        }
    }

    if !spec.is_casted() {
        execute_aimed_ability(
            commands,
            req.ability,
            player_id,
            sanitized_aim,
            now_raw,
            hitboxes,
            spatial_query,
            world_filter,
            snapshot_by_id,
            units,
            pending_events,
        );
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

#[allow(clippy::too_many_arguments)]
fn execute_aimed_ability(
    commands: &mut Commands,
    ability: AbilityId,
    caster_id: EntityId,
    aim: AimData,
    now_raw: u64,
    hitboxes: &[UnitHitbox],
    spatial_query: &SpatialQuery,
    world_filter: &SpatialQueryFilter,
    snapshot_by_id: &mut HashMap<EntityId, UnitRow>,
    units: &mut Query<UnitCombatQueryItem<'_>>,
    pending_events: &mut Vec<CombatEventKind>,
) {
    let spec = ability.spec();
    let Some(&caster_row) = snapshot_by_id.get(&caster_id) else {
        return;
    };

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

    match spec.delivery {
        AbilityDelivery::MeleeCleave => {
            pending_events.push(CombatEventKind::MeleeCleave {
                caster: caster_id,
                origin: caster_row.position,
                yaw: aim.yaw,
                range: spec.range,
            });
            let hits = resolve_melee_cleave_hits(
                caster_row.position,
                aim.yaw,
                spec.range,
                MELEE_CLEAVE_HALF_ANGLE_RAD,
                caster_id,
                caster_row.faction,
                hitboxes,
            );
            if !hits.is_empty() {
                mark_unit_in_combat(caster_row.ecs_entity, now_raw, units);
            }
            for target_id in hits {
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
        AbilityDelivery::Projectile => {
            let spawn_pos = caster_row.position + Vec3::Y * PROJECTILE_MUZZLE_OFFSET_Y;
            let velocity = aim.direction * spec.projectile_speed;
            commands.spawn((
                ProjectileState {
                    ability,
                    owner_id: caster_id,
                    position: spawn_pos,
                    velocity,
                },
                ServerProjectile {
                    ability,
                    owner_id: caster_id,
                    owner_faction: caster_row.faction,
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
                caster_row.position,
                aim.ground_point,
                spec.range,
                spatial_query,
                world_filter,
            );
            pending_events.push(CombatEventKind::GroundAoeBurst {
                caster: caster_id,
                ability,
                center,
                radius: spec.radius,
                is_heal: spec.is_heal,
            });
            let hits = resolve_ground_aoe_hits(
                center,
                spec.radius,
                spec.is_heal,
                caster_id,
                caster_row.faction,
                hitboxes,
            );
            if spec.is_heal {
                for target_id in hits {
                    let Some(&target_row) = snapshot_by_id.get(&target_id) else {
                        continue;
                    };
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
                }
            } else {
                if !hits.is_empty() {
                    mark_unit_in_combat(caster_row.ecs_entity, now_raw, units);
                }
                for target_id in hits {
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
        }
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
        mut cast_comp,
        tel_comp,
        _,
        mut srv,
        npc_brain,
    )) = units.get_mut(target_row.ecs_entity)
    {
        srv.last_combat_tick = now_raw;
        let mut next = *vitals;
        next.in_combat = true;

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
                srv.buffered_ability = None;
                cast_comp.set_if_neq(CastState(None));
                if let Some(mut tel) = tel_comp {
                    tel.set_if_neq(EnemyTelegraph(None));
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
        None => pending_events.push(CombatEventKind::NpcMeleeHit {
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
