use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::ids::{EntityId, Tick};
use crate::messages::DEFAULT_TICK_RATE_HZ;

/// Responsive action-combat Global Cooldown (`0.6 s` at 30 Hz).
pub const GCD_TICKS: u16 = (DEFAULT_TICK_RATE_HZ * 3) / 5;
/// Server-side spell/ability input buffer window (`200 ms` = `6` ticks at 30 Hz).
/// Pressing an ability just before GCD, cooldown, or cast completion queues it seamlessly.
pub const INPUT_BUFFER_TICKS: u16 = 6;
/// Ticks without combat activity before dropping out of combat (`5.0 s` at 30 Hz).
pub const COMBAT_DROP_TICKS: u32 = (DEFAULT_TICK_RATE_HZ as u32) * 5;
/// Player respawn delay after death (`5.0 s` at 30 Hz).
pub const PLAYER_RESPAWN_TICKS: u32 = (DEFAULT_TICK_RATE_HZ as u32) * 5;
/// Hostile NPC respawn delay after death (`8.0 s` at 30 Hz).
pub const NPC_RESPAWN_TICKS: u32 = (DEFAULT_TICK_RATE_HZ as u32) * 8;
/// Cleave arc half-angle (`55°` each side = `110°` frontal cleave arc).
pub const MELEE_CLEAVE_HALF_ANGLE_RAD: f32 = 55.0_f32.to_radians();

/// Reliable ordered channel dedicated to aimed combat intents, action errors, and combat events.
pub struct CombatChannel;

/// Faction alignment determining attackability and friendly/hostile UI coloring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub enum Faction {
    Player,
    HostileNpc,
    TrainingDummy,
}

impl Faction {
    /// Returns `true` when `self` is allowed to damage `other`.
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

/// Number of abilities on the action bar (`1`–`5`, with `LMB` mirroring slot `1` Cleave).
pub const ABILITY_COUNT: usize = 5;

/// Delivery shape of an aimed action ability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
pub enum AbilityDelivery {
    /// Instant frontal cone cleave centered on the caster's aim yaw.
    MeleeCleave,
    /// Server-authoritative 3D travelling projectile colliding with terrain, walls, and enemies.
    Projectile,
    /// Ground-targeted circular area-of-effect centered at the aimed world point.
    GroundAoe,
}

/// Mouse-aimed action combat ability kit.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Reflect)]
#[repr(u8)]
pub enum AbilityId {
    #[default]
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

    /// Shared authoritative specification for every aimed skillshot.
    #[must_use]
    pub const fn spec(self) -> AbilitySpec {
        match self {
            Self::Strike => AbilitySpec {
                id: Self::Strike,
                name: "Cleave",
                hotkey: "LMB/1",
                delivery: AbilityDelivery::MeleeCleave,
                mana_cost: 0,
                cast_ticks: 0,
                cooldown_ticks: (DEFAULT_TICK_RATE_HZ * 6) / 5, // 1.2 s
                range: 3.8,
                radius: 0.0,
                projectile_speed: 0.0,
                amount: 24,
                is_heal: false,
                triggers_gcd: true,
            },
            Self::Fireball => AbilitySpec {
                id: Self::Fireball,
                name: "Fireball",
                hotkey: "2",
                delivery: AbilityDelivery::Projectile,
                mana_cost: 20,
                cast_ticks: (DEFAULT_TICK_RATE_HZ * 6) / 5, // 1.2 s cast (moveable at 65%)
                cooldown_ticks: 0,
                range: 32.0,
                radius: 0.38,
                projectile_speed: 24.0,
                amount: 42,
                is_heal: false,
                triggers_gcd: true,
            },
            Self::Smite => AbilitySpec {
                id: Self::Smite,
                name: "Quick Bolt",
                hotkey: "3",
                delivery: AbilityDelivery::Projectile,
                mana_cost: 15,
                cast_ticks: 0,
                cooldown_ticks: (DEFAULT_TICK_RATE_HZ * 7) / 2, // 3.5 s
                range: 30.0,
                radius: 0.30,
                projectile_speed: 36.0,
                amount: 22,
                is_heal: false,
                triggers_gcd: true,
            },
            Self::LesserHeal => AbilitySpec {
                id: Self::LesserHeal,
                name: "Heal Ring",
                hotkey: "4",
                delivery: AbilityDelivery::GroundAoe,
                mana_cost: 25,
                cast_ticks: DEFAULT_TICK_RATE_HZ, // 1.0 s cast (moveable at 65%)
                cooldown_ticks: DEFAULT_TICK_RATE_HZ * 5, // 5.0 s
                range: 24.0,
                radius: 4.5,
                projectile_speed: 0.0,
                amount: 40,
                is_heal: true,
                triggers_gcd: true,
            },
            Self::ArcaneNova => AbilitySpec {
                id: Self::ArcaneNova,
                name: "Arcane Blast",
                hotkey: "5",
                delivery: AbilityDelivery::GroundAoe,
                mana_cost: 25,
                cast_ticks: 0,
                cooldown_ticks: (DEFAULT_TICK_RATE_HZ * 13) / 2, // 6.5 s
                range: 24.0,
                radius: 5.0,
                projectile_speed: 0.0,
                amount: 30,
                is_heal: false,
                triggers_gcd: true,
            },
        }
    }
}

/// Static definition of an aimed ability's rules and timings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AbilitySpec {
    pub id: AbilityId,
    pub name: &'static str,
    pub hotkey: &'static str,
    pub delivery: AbilityDelivery,
    pub mana_cost: u32,
    pub cast_ticks: u16,
    pub cooldown_ticks: u16,
    /// Reach for melee cleave, max travel distance for projectiles, or max placement range for ground AoEs.
    pub range: f32,
    /// Hit radius for projectiles or blast radius for ground AoEs.
    pub radius: f32,
    /// Travel speed in m/s for projectile abilities (`0.0` for non-projectiles).
    pub projectile_speed: f32,
    pub amount: u32,
    pub is_heal: bool,
    pub triggers_gcd: bool,
}

impl AbilitySpec {
    #[must_use]
    pub const fn is_casted(&self) -> bool {
        self.cast_ticks > 0
    }
}

/// Sanitized client crosshair aim snapshot sent with aimed ability requests.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct AimData {
    /// Horizontal aim yaw matching `mmo-sim` (`0` = `-Z`).
    pub yaw: f32,
    /// Unit 3D direction from caster chest toward the crosshair aim point.
    pub direction: Vec3,
    /// 3D world point under the crosshair (for ground-targeted AoEs).
    pub ground_point: Vec3,
}

impl AimData {
    /// Sanitizes untrusted client floats so server combat math can never encounter NaN/Inf.
    #[must_use]
    pub fn sanitized(self, fallback_pos: Vec3) -> Self {
        let yaw = if self.yaw.is_finite() {
            self.yaw.rem_euclid(std::f32::consts::TAU)
        } else {
            0.0
        };
        let fallback_dir = Quat::from_rotation_y(yaw) * Vec3::NEG_Z;
        let direction = if self.direction.is_finite() && self.direction.length_squared() > 1e-6 {
            self.direction.normalize()
        } else {
            fallback_dir
        };
        let ground_point = if self.ground_point.is_finite() {
            self.ground_point
        } else {
            fallback_pos
        };
        Self {
            yaw,
            direction,
            ground_point,
        }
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

/// Active in-progress spell cast replicated to clients for smooth cast bars (clock-independent).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct ActiveCast {
    pub ability: AbilityId,
    pub aim: AimData,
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
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct CastState(pub Option<ActiveCast>);

/// Geometric footprint of a telegraphed enemy attack that players can read and sidestep.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub enum TelegraphShape {
    /// Frontal cleave cone centered on `origin`, facing `yaw`.
    Cone { range: f32, half_angle_rad: f32 },
    /// Ground slam circle centered on `origin`.
    Circle { radius: f32 },
}

/// Active wind-up telegraph locked in world space before an enemy attack strikes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct ActiveTelegraph {
    pub shape: TelegraphShape,
    pub origin: Vec3,
    pub yaw: f32,
    pub elapsed_ticks: u16,
    pub total_ticks: u16,
}

impl ActiveTelegraph {
    #[must_use]
    pub fn progress(&self) -> f32 {
        if self.total_ticks == 0 {
            1.0
        } else {
            (f32::from(self.elapsed_ticks) / f32::from(self.total_ticks)).clamp(0.0, 1.0)
        }
    }
}

/// Replicated enemy attack wind-up telegraph (zero mutations when `None`).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct EnemyTelegraph(pub Option<ActiveTelegraph>);

/// Replicated authoritative cooldown state (zero mutations once timers hit 0).
#[derive(
    Component, Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect,
)]
pub struct CombatCooldowns {
    pub gcd_remaining_ticks: u16,
    pub ability_remaining_ticks: [u16; ABILITY_COUNT],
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

/// Server-authoritative 3D skillshot projectile replicated & interpolated smoothly on all clients.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct ProjectileState {
    pub ability: AbilityId,
    pub owner_id: EntityId,
    pub position: Vec3,
    pub velocity: Vec3,
}

/// Linear interpolation function registered with `lightyear` for smooth remote/local projectiles.
#[must_use]
pub fn lerp_projectile_state(
    start: ProjectileState,
    end: ProjectileState,
    t: f32,
) -> ProjectileState {
    ProjectileState {
        position: start.position.lerp(end.position, t),
        velocity: start.velocity.lerp(end.velocity, t),
        ..end
    }
}

/// Client -> Server: request to fire or begin casting an aimed ability.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct UseAbilityRequest {
    pub ability: AbilityId,
    pub aim: AimData,
}

/// Client -> Server: live crosshair aim update while casting a spell so players can lead moving
/// targets or adjust ground AoE placement right up until cast release.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct UpdateCastAimRequest {
    pub aim: AimData,
}

/// Client -> Server: explicitly cancel any active cast (e.g. pressing Escape).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct CancelCastRequest;

/// Server -> Client (requesting player only): reason an ability/action was rejected or cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum ActionErrorKind {
    CasterDead,
    NotEnoughMana,
    OnCooldown,
    OnGcd,
    AlreadyCasting,
    Cancelled,
}

impl ActionErrorKind {
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::CasterDead => "You are dead.",
            Self::NotEnoughMana => "Not enough mana.",
            Self::OnCooldown => "Ability is not ready yet.",
            Self::OnGcd => "Not ready yet (GCD).",
            Self::AlreadyCasting => "Another cast is in progress.",
            Self::Cancelled => "Cast cancelled.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct ActionError {
    pub reason: ActionErrorKind,
}

/// Server -> Client broadcast event describing authoritative action-combat outcomes for VFX & log.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub enum CombatEventKind {
    AbilityHit {
        caster: EntityId,
        target: EntityId,
        ability: AbilityId,
        amount: u32,
        is_heal: bool,
    },
    NpcMeleeHit {
        attacker: EntityId,
        target: EntityId,
        amount: u32,
    },
    MeleeCleave {
        caster: EntityId,
        origin: Vec3,
        yaw: f32,
        range: f32,
    },
    GroundAoeBurst {
        caster: EntityId,
        ability: AbilityId,
        center: Vec3,
        radius: f32,
        is_heal: bool,
    },
    ProjectileImpact {
        ability: AbilityId,
        position: Vec3,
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct CombatEvent {
    pub tick: Tick,
    pub kind: CombatEventKind,
}
