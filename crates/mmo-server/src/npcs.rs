use bevy::prelude::*;
use lightyear::prelude::*;
use mmo_protocol::{
    CastState, CharacterState, CombatVitals, CurrentTarget, EntityId, Faction, InputCommand,
    NetEntityId, PlayerAppearance, UnitFaction,
};
use mmo_sim::{PendingInput, WorldTerrainConfig, horizontal_distance, yaw_toward};

use crate::ServerIdAllocator;
use crate::combat::ServerCombatState;

/// Authoritative NPC AI state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NpcAiState {
    Idle,
    Chasing(EntityId),
    Evading,
}

/// Server-only NPC behavior & leash configuration (never replicated to clients).
#[derive(Component, Debug, Clone)]
pub struct NpcBrain {
    pub home_position: Vec3,
    pub home_yaw: f32,
    pub aggro_radius: f32,
    pub leash_radius: f32,
    pub attack_damage: u32,
    pub attack_range: f32,
    pub attack_interval_ticks: u16,
    pub swing_cooldown_ticks: u16,
    pub move_speed_scale: f32,
    pub state: NpcAiState,
}

impl NpcBrain {
    pub fn aggro_on(&mut self, attacker: EntityId) {
        if self.attack_damage == 0 {
            return;
        }
        if !matches!(self.state, NpcAiState::Evading) {
            self.state = NpcAiState::Chasing(attacker);
        }
    }
}

struct NpcSpawnSpec {
    name: &'static str,
    archetype: &'static str,
    faction: Faction,
    color_rgba: [f32; 4],
    x: f32,
    z: f32,
    yaw: f32,
    max_hp: u32,
    aggro_radius: f32,
    leash_radius: f32,
    attack_damage: u32,
}

const ZONE_NPCS: &[NpcSpawnSpec] = &[
    // Stationary training dummy right near the north plaza & pillar (great for testing LoS, GCD, casts).
    NpcSpawnSpec {
        name: "Training Dummy",
        archetype: "training_dummy",
        faction: Faction::TrainingDummy,
        color_rgba: [0.85, 0.72, 0.35, 1.0],
        x: -3.5,
        z: -6.5,
        yaw: std::f32::consts::PI,
        max_hp: 600,
        aggro_radius: 0.0,
        leash_radius: 0.0,
        attack_damage: 0,
    },
    NpcSpawnSpec {
        name: "Kobold Scout",
        archetype: "hostile_npc",
        faction: Faction::HostileNpc,
        color_rgba: [0.82, 0.24, 0.20, 1.0],
        x: 15.0,
        z: -10.0,
        yaw: 0.8,
        max_hp: 90,
        aggro_radius: 9.0,
        leash_radius: 26.0,
        attack_damage: 10,
    },
    NpcSpawnSpec {
        name: "Defias Bruiser",
        archetype: "hostile_npc",
        faction: Faction::HostileNpc,
        color_rgba: [0.68, 0.16, 0.22, 1.0],
        x: -14.0,
        z: -13.0,
        yaw: -0.7,
        max_hp: 120,
        aggro_radius: 9.0,
        leash_radius: 26.0,
        attack_damage: 14,
    },
    NpcSpawnSpec {
        name: "Timber Wolf",
        archetype: "hostile_npc",
        faction: Faction::HostileNpc,
        color_rgba: [0.58, 0.30, 0.22, 1.0],
        x: 12.0,
        z: 13.0,
        yaw: 2.3,
        max_hp: 85,
        aggro_radius: 10.0,
        leash_radius: 26.0,
        attack_damage: 11,
    },
    NpcSpawnSpec {
        name: "Hill Marauder",
        archetype: "hostile_npc",
        faction: Faction::HostileNpc,
        color_rgba: [0.76, 0.20, 0.32, 1.0],
        x: -16.0,
        z: 14.0,
        yaw: -2.4,
        max_hp: 110,
        aggro_radius: 9.0,
        leash_radius: 26.0,
        attack_damage: 13,
    },
];

pub(crate) fn spawn_zone_npcs(
    mut commands: Commands,
    terrain: Res<WorldTerrainConfig>,
    mut allocator: ResMut<ServerIdAllocator>,
) {
    for spec in ZONE_NPCS {
        let entity_id = allocator.alloc_entity_id();
        let ground_y = terrain.sample_height(spec.x, spec.z);
        let initial_state = CharacterState::standing_at(spec.x, ground_y, spec.z, spec.yaw);

        commands.spawn((
            NetEntityId(entity_id),
            PlayerAppearance {
                display_name: spec.name.to_string(),
                archetype: spec.archetype.to_string(),
                color_rgba: spec.color_rgba,
            },
            UnitFaction(spec.faction),
            CombatVitals::npc_default(spec.max_hp),
            CurrentTarget::default(),
            CastState::default(),
            initial_state,
            PendingInput::default(),
            Transform::from_translation(initial_state.position)
                .with_rotation(Quat::from_rotation_y(initial_state.yaw)),
            ServerCombatState::new(initial_state.position, initial_state.yaw),
            NpcBrain {
                home_position: initial_state.position,
                home_yaw: initial_state.yaw,
                aggro_radius: spec.aggro_radius,
                leash_radius: spec.leash_radius,
                attack_damage: spec.attack_damage,
                attack_range: 3.2,
                attack_interval_ticks: 60,
                swing_cooldown_ticks: 0,
                move_speed_scale: 0.78,
                state: NpcAiState::Idle,
            },
            Replicate::to_clients(NetworkTarget::All),
            InterpolationTarget::to_clients(NetworkTarget::All),
        ));
    }
}

/// Drives authoritative NPC movement intent (`PendingInput`) inside `SimSet::Input`
/// so NPCs step through `mmo-sim`'s exact `avian3d` capsule controller.
pub(crate) fn drive_npc_ai_movement(
    players: Query<(&NetEntityId, &CharacterState, &CombatVitals, &UnitFaction), Without<NpcBrain>>,
    mut npcs: Query<(
        &CharacterState,
        &mut CombatVitals,
        &mut CurrentTarget,
        &mut PendingInput,
        &mut NpcBrain,
    )>,
) {
    let alive_players: Vec<(EntityId, Vec3)> = players
        .iter()
        .filter(|(_, _, vitals, faction)| vitals.alive && faction.0 == Faction::Player)
        .map(|(id, state, _, _)| (id.0, state.position))
        .collect();

    for (state, mut vitals, mut current_target, mut pending_input, mut brain) in &mut npcs {
        if !vitals.alive || brain.attack_damage == 0 {
            pending_input.0 = InputCommand {
                yaw: state.yaw,
                ..Default::default()
            };
            continue;
        }

        match brain.state {
            NpcAiState::Idle => {
                // Acquire nearest living player within aggro radius.
                let nearest = alive_players
                    .iter()
                    .map(|&(id, pos)| (horizontal_distance(state.position, pos), id))
                    .filter(|&(dist, _)| dist <= brain.aggro_radius)
                    .min_by(|a, b| a.0.total_cmp(&b.0));

                if let Some((_, target_id)) = nearest {
                    brain.state = NpcAiState::Chasing(target_id);
                    current_target.set_if_neq(CurrentTarget(Some(target_id)));
                    let mut next_vitals = *vitals;
                    next_vitals.in_combat = true;
                    vitals.set_if_neq(next_vitals);
                } else {
                    pending_input.0 = InputCommand {
                        yaw: brain.home_yaw,
                        ..Default::default()
                    };
                }
            }
            NpcAiState::Chasing(target_id) => {
                let target_pos = alive_players
                    .iter()
                    .find(|&&(id, _)| id == target_id)
                    .map(|&(_, pos)| pos);

                let dist_from_home = horizontal_distance(state.position, brain.home_position);
                let Some(target_pos) = target_pos.filter(|_| dist_from_home <= brain.leash_radius)
                else {
                    // Target died, disconnected, or pulled past leash radius -> evade home at full HP.
                    brain.state = NpcAiState::Evading;
                    current_target.set_if_neq(CurrentTarget(None));
                    let mut reset_vitals = *vitals;
                    reset_vitals.hp = reset_vitals.max_hp;
                    reset_vitals.in_combat = false;
                    vitals.set_if_neq(reset_vitals);
                    continue;
                };

                current_target.set_if_neq(CurrentTarget(Some(target_id)));
                let desired_yaw = yaw_toward(state.position, target_pos).unwrap_or(state.yaw);
                let dist = horizontal_distance(state.position, target_pos);
                let move_forward = if dist > brain.attack_range * 0.78 {
                    brain.move_speed_scale
                } else {
                    0.0
                };
                pending_input.0 = InputCommand {
                    move_forward,
                    move_right: 0.0,
                    yaw: desired_yaw,
                    jump: false,
                };
            }
            NpcAiState::Evading => {
                let dist_home = horizontal_distance(state.position, brain.home_position);
                if dist_home <= 0.8 {
                    brain.state = NpcAiState::Idle;
                    current_target.set_if_neq(CurrentTarget(None));
                    let mut reset_vitals = *vitals;
                    reset_vitals.hp = reset_vitals.max_hp;
                    reset_vitals.in_combat = false;
                    vitals.set_if_neq(reset_vitals);
                    pending_input.0 = InputCommand {
                        yaw: brain.home_yaw,
                        ..Default::default()
                    };
                } else {
                    let desired_yaw =
                        yaw_toward(state.position, brain.home_position).unwrap_or(brain.home_yaw);
                    pending_input.0 = InputCommand {
                        move_forward: 1.0,
                        move_right: 0.0,
                        yaw: desired_yaw,
                        jump: false,
                    };
                }
            }
        }
    }
}
