use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::ids::{EntityId, Tick};
use crate::messages::DEFAULT_TICK_RATE_HZ;

/// Global Cooldown duration in simulation ticks (`1.5 s` at 30 Hz — Classic WoW standard).
pub const GCD_TICKS: u16 = (DEFAULT_TICK_RATE_HZ * 3) / 2;
/// Base melee auto-attack swing interval (`2.0 s` at 30 Hz).
pub const AUTO_ATTACK_INTERVAL_TICKS: u16 = DEFAULT_TICK_RATE_HZ * 2;
/// Standard melee reach in meters (capsule-center to capsule-center).
pub const AUTO_ATTACK_RANGE: f32 = 3.5;
/// Base player melee auto-attack damage.
pub const AUTO_ATTACK_DAMAGE: u32 = 12;
/// Ticks without combat activity before dropping out of combat (`5.0 s` at 30 Hz).
pub const COMBAT_DROP_TICKS: u32 = (DEFAULT_TICK_RATE_HZ as u32) * 5;
/// Player respawn delay after death (`5.0 s` at 30 Hz).
pub const PLAYER_RESPAWN_TICKS: u32 = (DEFAULT_TICK_RATE_HZ as u32) * 5;
/// Hostile NPC respawn delay after death (`8.0 s` at 30 Hz).
pub const NPC_RESPAWN_TICKS: u32 = (DEFAULT_TICK_RATE_HZ as u32) * 8;
/// Maximum range for Tab-target acquisition in meters.
pub const TAB_TARGET_MAX_RANGE: f32 = 36.0;
/// Front hemisphere half-angle required for directional melee & spells (`90°` each side = `180°` arc).
pub const FACING_HALF_ANGLE_RAD: f32 = std::f32::consts::FRAC_PI_2;
/// Maximum movement speed (m/s) allowed before a casted spell is interrupted by movement.
pub const CAST_INTERRUPT_SPEED_THRESHOLD: f32 = 0.25;

/// Reliable ordered channel dedicated to combat intents, action errors, and combat events.
pub struct CombatChannel;

/// Faction alignment determining attackability and friendly/hostile UI coloring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub enum Faction {
    Player,
    HostileNpc,
    TrainingDummy,
}

impl Faction {
    /// Returns `true` when `self` is allowed to attack `other`.
    #[must_use]
    pub const fn is_hostile_to(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Player, Self::HostileNpc | Self::TrainingDummy)
                | (Self::HostileNpc, Self::Player)
        )
    }

    /// Returns `true` when `self` may heal/assist `other`.
    #[must_use]
    pub const fn is_friendly_to(self, other: Self) -> bool {
        matches!((self, other), (Self::Player, Self::Player))
    }
}

/// Replicated faction component attached to every combat-capable unit (players and NPCs).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub struct UnitFaction(pub Faction);

/// Number of abilities on the experimental Classic WoW action bar.
pub const ABILITY_COUNT: usize = 5;

/// Experimental Classic WoW ability kit covering melee instant, casted nuke, instant ranged,
/// casted heal, and self-centered AoE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
#[repr(u8)]
pub enum AbilityId {
    Strike = 0,
    Fireball = 1,
    Smite = 2,
    LesserHeal = 3,
    ArcaneNova = 4,
}

impl AbilityId {
    pub const ALL: [Self; ABILITY_COUNT] = [
        Self::Strike,
        Self::Fireball,
        Self::Smite,
        Self::LesserHeal,
        Self::ArcaneNova,
    ];

    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Shared authoritative specification for every ability (used identically by server & client UI).
    #[must_use]
    pub const fn spec(self) -> AbilitySpec {
        match self {
            Self::Strike => AbilitySpec {
                id: Self::Strike,
                name: "Strike",
                hotkey: "1",
                mana_cost: 0,
                cast_ticks: 0,
                cooldown_ticks: DEFAULT_TICK_RATE_HZ * 4, // 4.0 s
                range: AUTO_ATTACK_RANGE,
                aoe_radius: 0.0,
                amount: 22,
                is_heal: false,
                requires_facing: true,
                requires_los: false,
                triggers_gcd: true,
                enables_auto_attack: true,
            },
            Self::Fireball => AbilitySpec {
                id: Self::Fireball,
                name: "Fireball",
                hotkey: "2",
                mana_cost: 20,
                cast_ticks: DEFAULT_TICK_RATE_HZ * 2, // 2.0 s cast
                cooldown_ticks: 0,
                range: 28.0,
                aoe_radius: 0.0,
                amount: 38,
                is_heal: false,
                requires_facing: true,
                requires_los: true,
                triggers_gcd: true,
                enables_auto_attack: false,
            },
            Self::Smite => AbilitySpec {
                id: Self::Smite,
                name: "Quick Bolt",
                hotkey: "3",
                mana_cost: 15,
                cast_ticks: 0,
                cooldown_ticks: DEFAULT_TICK_RATE_HZ * 6, // 6.0 s
                range: 26.0,
                aoe_radius: 0.0,
                amount: 18,
                is_heal: false,
                requires_facing: true,
                requires_los: true,
                triggers_gcd: true,
                enables_auto_attack: false,
            },
            Self::LesserHeal => AbilitySpec {
                id: Self::LesserHeal,
                name: "Lesser Heal",
                hotkey: "4",
                mana_cost: 25,
                cast_ticks: (DEFAULT_TICK_RATE_HZ * 3) / 2, // 1.5 s cast
                cooldown_ticks: 0,
                range: 28.0,
                aoe_radius: 0.0,
                amount: 35,
                is_heal: true,
                requires_facing: false,
                requires_los: true,
                triggers_gcd: true,
                enables_auto_attack: false,
            },
            Self::ArcaneNova => AbilitySpec {
                id: Self::ArcaneNova,
                name: "Arcane Nova",
                hotkey: "5",
                mana_cost: 25,
                cast_ticks: 0,
                cooldown_ticks: DEFAULT_TICK_RATE_HZ * 8, // 8.0 s
                range: 0.0,
                aoe_radius: 6.5,
                amount: 26,
                is_heal: false,
                requires_facing: false,
                requires_los: false,
                triggers_gcd: true,
                enables_auto_attack: false,
            },
        }
    }
}

/// Static definition of an ability's rules and timings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AbilitySpec {
    pub id: AbilityId,
    pub name: &'static str,
    pub hotkey: &'static str,
    pub mana_cost: u32,
    pub cast_ticks: u16,
    pub cooldown_ticks: u16,
    pub range: f32,
    pub aoe_radius: f32,
    pub amount: u32,
    pub is_heal: bool,
    pub requires_facing: bool,
    pub requires_los: bool,
    pub triggers_gcd: bool,
    pub enables_auto_attack: bool,
}

impl AbilitySpec {
    #[must_use]
    pub const fn is_self_aoe(&self) -> bool {
        self.aoe_radius > 0.0
    }

    #[must_use]
    pub const fn is_casted(&self) -> bool {
        self.cast_ticks > 0
    }
}

/// Replicated authoritative health, mana, alive, and combat status.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct CombatVitals {
    pub hp: u32,
    pub max_hp: u32,
    pub mana: u32,
    pub max_mana: u32,
    pub alive: bool,
    pub in_combat: bool,
}

impl CombatVitals {
    #[must_use]
    pub const fn new_full(max_hp: u32, max_mana: u32) -> Self {
        Self {
            hp: max_hp,
            max_hp,
            mana: max_mana,
            max_mana,
            alive: true,
            in_combat: false,
        }
    }

    #[must_use]
    pub const fn player_default() -> Self {
        Self::new_full(120, 100)
    }

    #[must_use]
    pub const fn npc_default(max_hp: u32) -> Self {
        Self::new_full(max_hp, 0)
    }

    #[must_use]
    pub fn hp_fraction(&self) -> f32 {
        if self.max_hp == 0 {
            0.0
        } else {
            (self.hp as f32 / self.max_hp as f32).clamp(0.0, 1.0)
        }
    }

    #[must_use]
    pub fn mana_fraction(&self) -> f32 {
        if self.max_mana == 0 {
            0.0
        } else {
            (self.mana as f32 / self.max_mana as f32).clamp(0.0, 1.0)
        }
    }
}

impl Default for CombatVitals {
    fn default() -> Self {
        Self::player_default()
    }
}

/// Replicated current target selection (`NetEntityId` of the targeted unit, if any).
#[derive(
    Component, Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect,
)]
pub struct CurrentTarget(pub Option<EntityId>);

/// Active in-progress spell cast replicated to clients for smooth cast bars (clock-independent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct ActiveCast {
    pub ability: AbilityId,
    pub target_id: Option<EntityId>,
    pub elapsed_ticks: u16,
    pub total_ticks: u16,
}

impl ActiveCast {
    #[must_use]
    pub fn progress(&self) -> f32 {
        if self.total_ticks == 0 {
            1.0
        } else {
            (f32::from(self.elapsed_ticks) / f32::from(self.total_ticks)).clamp(0.0, 1.0)
        }
    }

    #[must_use]
    pub fn remaining_secs(&self) -> f32 {
        let rem = self.total_ticks.saturating_sub(self.elapsed_ticks);
        f32::from(rem) / f32::from(DEFAULT_TICK_RATE_HZ)
    }
}

/// Replicated cast bar state on any unit (zero mutations when `None`).
#[derive(
    Component, Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect,
)]
pub struct CastState(pub Option<ActiveCast>);

/// Replicated authoritative cooldown & auto-attack state (zero mutations once timers hit 0).
#[derive(
    Component, Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect,
)]
pub struct CombatCooldowns {
    pub gcd_remaining_ticks: u16,
    pub ability_remaining_ticks: [u16; ABILITY_COUNT],
    pub auto_attack_active: bool,
}

impl CombatCooldowns {
    #[must_use]
    pub const fn remaining_for(&self, ability: AbilityId) -> u16 {
        self.ability_remaining_ticks[ability.index()]
    }

    #[must_use]
    pub const fn effective_remaining_for(&self, ability: AbilityId) -> u16 {
        let cd = self.ability_remaining_ticks[ability.index()];
        if ability.spec().triggers_gcd && self.gcd_remaining_ticks > cd {
            self.gcd_remaining_ticks
        } else {
            cd
        }
    }

    /// Decrements active timers by 1 tick; returns the updated copy (for `set_if_neq`).
    #[must_use]
    pub fn stepped(mut self) -> Self {
        self.gcd_remaining_ticks = self.gcd_remaining_ticks.saturating_sub(1);
        for rem in &mut self.ability_remaining_ticks {
            *rem = rem.saturating_sub(1);
        }
        self
    }
}

/// Client -> Server: request to set or clear the player's authoritative target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct SetTargetRequest {
    pub target_id: Option<EntityId>,
}

/// Client -> Server: request to cast/trigger an ability (optionally naming the intended target).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct UseAbilityRequest {
    pub ability: AbilityId,
    pub target_id: Option<EntityId>,
}

/// Client -> Server: toggle melee auto-attack on or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct ToggleAutoAttackRequest {
    pub enabled: bool,
}

/// Client -> Server: explicitly cancel any active cast (e.g. pressing Escape).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct CancelCastRequest;

/// Server -> Client (requesting player only): reason an ability/action was rejected or interrupted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum ActionErrorKind {
    NoTarget,
    InvalidTarget,
    TargetDead,
    CasterDead,
    OutOfRange,
    NotFacing,
    OutOfLineOfSight,
    NotEnoughMana,
    OnCooldown,
    OnGcd,
    AlreadyCasting,
    InterruptedByMovement,
    Cancelled,
}

impl ActionErrorKind {
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::NoTarget => "You have no target.",
            Self::InvalidTarget => "Invalid target.",
            Self::TargetDead => "Your target is dead.",
            Self::CasterDead => "You are dead.",
            Self::OutOfRange => "Out of range.",
            Self::NotFacing => "Target needs to be in front of you.",
            Self::OutOfLineOfSight => "Target not in line of sight.",
            Self::NotEnoughMana => "Not enough mana.",
            Self::OnCooldown => "Ability is not ready yet.",
            Self::OnGcd => "Not ready yet (GCD).",
            Self::AlreadyCasting => "Another action is in progress.",
            Self::InterruptedByMovement => "Interrupted!",
            Self::Cancelled => "Cast cancelled.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct ActionError {
    pub reason: ActionErrorKind,
}

/// Server -> Client broadcast event describing authoritative combat outcomes for VFX & combat log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum CombatEventKind {
    AbilityHit {
        caster: EntityId,
        target: EntityId,
        ability: AbilityId,
        amount: u32,
        is_heal: bool,
    },
    AutoAttackHit {
        attacker: EntityId,
        target: EntityId,
        amount: u32,
    },
    CastInterrupted {
        caster: EntityId,
        ability: AbilityId,
    },
    UnitDied {
        unit: EntityId,
        killer: Option<EntityId>,
    },
    UnitRespawned {
        unit: EntityId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct CombatEvent {
    pub tick: Tick,
    pub kind: CombatEventKind,
}
