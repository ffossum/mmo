//! Server-authoritative 30 Hz action-combat pipeline built with idiomatic Bevy ECS:
//! - Ordered `CombatSet` stages inside `FixedUpdate` (`SimSet::PostStep`)
//! - Typed Bevy `Message`s (`AbilityExecution`, `DamageIntent`, `HealIntent`, outbound network events)
//! - Clean `#[derive(QueryData)]` structs replacing monolithic multi-component tuples

mod casting;
mod commands;
mod projectiles;
mod telegraphs;
mod vitals;

use std::collections::HashMap;

use bevy::prelude::*;
use mmo_protocol::{
    AbilityId, ActionErrorKind, AimData, CombatEventKind, EntityId, Faction, UpdateCastAimRequest,
    UseAbilityRequest,
};
use mmo_sim::{SimSet, UnitHitbox};

pub use casting::should_buffer_ability;

/// Ordered combat sub-stages running at 30 Hz inside `FixedUpdate` (`SimSet::PostStep`).
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CombatSet {
    /// Step per-unit cooldowns/swing timers and refresh the per-tick entity/hitbox index.
    TickTimers,
    /// Process queued client intents, advance active casts, and drain 200 ms input buffers.
    Intents,
    /// Resolve instant & completed abilities (melee cleaves, projectiles, ground AoEs).
    ExecuteAbilities,
    /// Advance flying 3D projectiles and hostile NPC attack telegraphs.
    ProjectilesAndTelegraphs,
    /// Apply authoritative damage, healing, combat tagging, NPC aggro, and deaths.
    ApplyEffects,
    /// Handle combat drop timeouts, player regeneration ticks, and unit respawns.
    Lifecycle,
    /// Flush targeted `ActionError`s and broadcast `CombatEvent`s over `CombatChannel`.
    Dispatch,
}

/// Server-only per-unit combat timing, input buffer, and respawn metadata (never replicated).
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

/// Queued client combat intents drained every `Update` frame from `lightyear`'s
/// `MessageReceiver`s (before `Last` clears them) and executed deterministically at 30 Hz.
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

/// Lightweight per-tick lookup index avoiding O(N) scans or shadow component copies.
#[derive(Resource, Debug, Default)]
pub(crate) struct CombatSpatialIndex {
    pub entity_by_id: HashMap<EntityId, Entity>,
    pub entity_by_link: HashMap<Entity, Entity>,
    pub hitboxes: Vec<UnitHitbox>,
}

/// Internal Bevy `Message` requesting immediate execution of a validated instant or finished cast.
#[derive(Message, Debug, Clone, Copy)]
pub(crate) struct AbilityExecution {
    pub caster_entity: Entity,
    pub caster_id: EntityId,
    pub ability: AbilityId,
    pub aim: AimData,
}

/// Internal Bevy `Message` applying authoritative damage to a target unit.
#[derive(Message, Debug, Clone, Copy)]
pub(crate) struct DamageIntent {
    pub attacker: EntityId,
    pub target: EntityId,
    pub amount: u32,
    pub ability: Option<AbilityId>,
}

/// Internal Bevy `Message` applying authoritative healing to a target unit.
#[derive(Message, Debug, Clone, Copy)]
pub(crate) struct HealIntent {
    pub caster: EntityId,
    pub target: EntityId,
    pub amount: u32,
    pub ability: AbilityId,
}

/// Internal Bevy `Message` for a targeted `ActionError` sent to one client link.
#[derive(Message, Debug, Clone, Copy)]
pub(crate) struct OutboundActionError {
    pub link: Entity,
    pub reason: ActionErrorKind,
}

/// Internal Bevy `Message` for a broadcast `CombatEventKind` sent to all connected clients.
#[derive(Message, Debug, Clone, Copy)]
pub(crate) struct OutboundCombatEvent(pub CombatEventKind);

/// Self-contained server combat plugin wiring `CombatSet` stages and internal combat messages.
#[derive(Debug, Default, Clone, Copy)]
pub struct ServerCombatPlugin;

impl Plugin for ServerCombatPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<IncomingCombatCommands>()
            .init_resource::<CombatSpatialIndex>()
            .add_message::<AbilityExecution>()
            .add_message::<DamageIntent>()
            .add_message::<HealIntent>()
            .add_message::<OutboundActionError>()
            .add_message::<OutboundCombatEvent>()
            .configure_sets(
                FixedUpdate,
                (
                    CombatSet::TickTimers,
                    CombatSet::Intents,
                    CombatSet::ExecuteAbilities,
                    CombatSet::ProjectilesAndTelegraphs,
                    CombatSet::ApplyEffects,
                    CombatSet::Lifecycle,
                    CombatSet::Dispatch,
                )
                    .chain()
                    .in_set(SimSet::PostStep),
            )
            .add_systems(Update, commands::drain_client_combat_messages)
            .add_systems(
                FixedUpdate,
                (
                    casting::step_cooldowns_and_swing_timers,
                    casting::rebuild_combat_index,
                )
                    .in_set(CombatSet::TickTimers),
            )
            .add_systems(
                FixedUpdate,
                (
                    commands::process_incoming_commands,
                    casting::advance_active_casts,
                    commands::drain_input_buffers,
                )
                    .chain()
                    .in_set(CombatSet::Intents),
            )
            .add_systems(
                FixedUpdate,
                casting::execute_triggered_abilities.in_set(CombatSet::ExecuteAbilities),
            )
            .add_systems(
                FixedUpdate,
                (
                    projectiles::step_projectiles,
                    telegraphs::step_npc_telegraphs,
                )
                    .in_set(CombatSet::ProjectilesAndTelegraphs),
            )
            .add_systems(
                FixedUpdate,
                vitals::apply_damage_and_healing.in_set(CombatSet::ApplyEffects),
            )
            .add_systems(
                FixedUpdate,
                vitals::step_combat_drop_regen_and_respawns.in_set(CombatSet::Lifecycle),
            )
            .add_systems(
                FixedUpdate,
                vitals::dispatch_combat_network_messages.in_set(CombatSet::Dispatch),
            );
    }
}
