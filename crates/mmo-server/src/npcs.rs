use bevy::prelude::*;
use lightyear::prelude::*;
use mmo_protocol::{
    CastState, CharacterState, CombatVitals, EnemyTelegraph, EntityId, Faction, InputCommand,
    NetEntityId, PlayerAppearance, TelegraphShape, UnitFaction,
};
use mmo_sim::{
    PendingInput, SpatialQuery, WorldTerrainConfig, ZoneManifest, has_line_of_sight,
    horizontal_distance, world_solid_filter, yaw_toward,
};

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
    pub windup_ticks: u16,
    pub telegraph_shape: TelegraphShape,
    pub swing_cooldown_ticks: u16,
    pub los_lost_ticks: u16,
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
            self.los_lost_ticks = 0;
        }
    }
}

pub(crate) fn spawn_zone_npcs(
    mut commands: Commands,
    manifest: Res<ZoneManifest>,
    terrain: Res<WorldTerrainConfig>,
    mut allocator: ResMut<ServerIdAllocator>,
) {
    for spec in &manifest.npcs {
        let entity_id = allocator.alloc_entity_id();
        let [x, z] = spec.position;
        let ground_y = spec
            .y_override
            .unwrap_or_else(|| terrain.sample_height(x, z));
        let yaw = spec.yaw_deg.to_radians().rem_euclid(std::f32::consts::TAU);
        let initial_state = CharacterState::standing_at(x, ground_y, z, yaw);

        commands.spawn((
            (
                NetEntityId(entity_id),
                PlayerAppearance {
                    display_name: spec.name.clone(),
                    archetype: spec.archetype.clone(),
                    color_rgba: spec.color_rgba,
                },
                UnitFaction(spec.faction),
                CombatVitals::npc_default(spec.max_hp),
                CastState::default(),
                EnemyTelegraph::default(),
            ),
            (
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
                    attack_range: spec.attack_range,
                    attack_interval_ticks: spec.attack_interval_ticks,
                    windup_ticks: spec.windup_ticks,
                    telegraph_shape: spec.telegraph.into(),
                    swing_cooldown_ticks: 0,
                    los_lost_ticks: 0,
                    move_speed_scale: spec.move_speed_scale,
                    state: NpcAiState::Idle,
                },
            ),
            (
                Replicate::to_clients(NetworkTarget::All),
                InterpolationTarget::to_clients(NetworkTarget::All),
            ),
        ));
    }
}

/// Ticks of continuous broken line-of-sight before a chasing NPC gives up and evades home (4.0 s).
const CHASE_LOS_EVADE_TICKS: u16 = 120;
/// Faster evade when target is vertically unreachable directly above/below (e.g. cave roof, 1.0 s).
const CHASE_VERTICAL_EVADE_TICKS: u16 = 30;

/// Drives authoritative NPC movement intent (`PendingInput`) inside `SimSet::Input`
/// so NPCs step through `mmo-sim`'s exact `avian3d` capsule controller.
/// NPCs stand planted while winding up a telegraphed attack so players can sidestep it.
pub(crate) fn drive_npc_ai_movement(
    spatial_query: SpatialQuery,
    players: Query<(&NetEntityId, &CharacterState, &CombatVitals, &UnitFaction), Without<NpcBrain>>,
    mut npcs: Query<(
        &CharacterState,
        &mut CombatVitals,
        &EnemyTelegraph,
        &mut PendingInput,
        &mut NpcBrain,
    )>,
) {
    let world_filter = world_solid_filter();
    let alive_players: Vec<(EntityId, Vec3)> = players
        .iter()
        .filter(|(_, _, vitals, faction)| vitals.alive && faction.0 == Faction::Player)
        .map(|(id, state, _, _)| (id.0, state.position))
        .collect();

    for (state, mut vitals, telegraph, mut pending_input, mut brain) in &mut npcs {
        if !vitals.alive || brain.attack_damage == 0 {
            pending_input.0 = InputCommand {
                yaw: state.yaw,
                ..Default::default()
            };
            continue;
        }

        // Plant NPC feet and lock facing during a telegraphed wind-up so players can dodge!
        if let Some(active) = telegraph.0 {
            pending_input.0 = InputCommand {
                yaw: active.yaw,
                ..Default::default()
            };
            continue;
        }

        match brain.state {
            NpcAiState::Idle => {
                // Acquire nearest living player within 3D aggro radius AND unobstructed line of sight
                // (prevents aggroing through cave roofs, walls, pillars, or hills).
                let nearest = alive_players
                    .iter()
                    .filter_map(|&(id, pos)| {
                        let dist = state.position.distance(pos);
                        (dist <= brain.aggro_radius
                            && has_line_of_sight(
                                state.position,
                                pos,
                                &spatial_query,
                                &world_filter,
                            ))
                        .then_some((dist, id))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0));

                if let Some((_, target_id)) = nearest {
                    brain.state = NpcAiState::Chasing(target_id);
                    brain.los_lost_ticks = 0;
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
                    brain.los_lost_ticks = 0;
                    let mut reset_vitals = *vitals;
                    reset_vitals.hp = reset_vitals.max_hp;
                    reset_vitals.in_combat = false;
                    vitals.set_if_neq(reset_vitals);
                    continue;
                };

                let has_los =
                    has_line_of_sight(state.position, target_pos, &spatial_query, &world_filter);
                if has_los {
                    brain.los_lost_ticks = 0;
                } else {
                    brain.los_lost_ticks = brain.los_lost_ticks.saturating_add(1);
                }

                let dist = horizontal_distance(state.position, target_pos);
                let vertical_gap = (target_pos.y - state.position.y).abs();
                let unreachable_vertical = !has_los
                    && dist <= brain.attack_range + 1.5
                    && vertical_gap > 3.0
                    && brain.los_lost_ticks >= CHASE_VERTICAL_EVADE_TICKS;

                if brain.los_lost_ticks >= CHASE_LOS_EVADE_TICKS || unreachable_vertical {
                    brain.state = NpcAiState::Evading;
                    brain.los_lost_ticks = 0;
                    let mut reset_vitals = *vitals;
                    reset_vitals.hp = reset_vitals.max_hp;
                    reset_vitals.in_combat = false;
                    vitals.set_if_neq(reset_vitals);
                    continue;
                }

                let desired_yaw = yaw_toward(state.position, target_pos).unwrap_or(state.yaw);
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
                    brain.los_lost_ticks = 0;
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
