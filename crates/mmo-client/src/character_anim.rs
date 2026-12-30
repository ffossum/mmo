use std::collections::HashMap;

use bevy::animation::{AnimationTargetId, RepeatAnimation};
use bevy::gltf::Gltf;
use bevy::prelude::*;
use lightyear::prelude::Interpolated;
use mmo_protocol::{
    CHARACTER_HALF_HEIGHT, CastState, CharacterState, CombatEventKind, CombatVitals, EntityId,
    NetEntityId, ProjectileState, SKIN_WIDTH,
};
use mmo_sim::forward_from_yaw;

use crate::characters::CharacterVisualSet;
use crate::net::IncomingCombatEvent;

/// Prepared runtime glTF asset for playable humanoid characters (in-place animations, no root motion).
pub const PLAYER_CHARACTER_MODEL_ASSET: &str = "models/characters/UAL1_Standard.glb";

const UPPER_BODY_ROOT_BONE: &str = "spine_01";
const MASK_GROUP_UPPER_BODY: u32 = 0;
const MASK_GROUP_LOWER_BODY: u32 = 1;

const WALK_NATURAL_SPEED: f32 = 1.0;
const JOG_NATURAL_SPEED: f32 = 5.36;
const MOVE_SPEED_THRESHOLD: f32 = 0.25;
const WALK_TO_JOG_THRESHOLD: f32 = 2.6;
const BACKPEDAL_DOT_THRESHOLD: f32 = -0.4;
const JUMP_START_WINDOW_SECS: f32 = 0.28;
const LAND_MIN_AIRTIME_SECS: f32 = 0.12;
const LAND_RECOVERY_SECS: f32 = 0.34;
const SPELL_ENTER_WINDOW_SECS: f32 = 0.30;
const SWORD_ATTACK_OVERLAY_SECS: f32 = 0.72;
const SPELL_SHOOT_OVERLAY_SECS: f32 = 0.40;
const HIT_FLINCH_OVERLAY_SECS: f32 = 0.30;

/// Exact animation clip names expected inside `UAL1_Standard.glb`.
pub const REQUIRED_PLAYER_CLIPS: [&str; 13] = [
    "Idle_Loop",
    "Sword_Idle",
    "Walk_Loop",
    "Jog_Fwd_Loop",
    "Jump_Start",
    "Jump_Loop",
    "Jump_Land",
    "Sword_Attack",
    "Spell_Simple_Enter",
    "Spell_Simple_Idle_Loop",
    "Spell_Simple_Shoot",
    "Hit_Chest",
    "Death01",
];

/// Local transform aligning `UAL1_Standard.glb` (feet at `y = 0`, facing `+Z`) to
/// `CharacterVisual`'s capsule-center origin (`CHARACTER_HALF_HEIGHT + SKIN_WIDTH` above floor,
/// facing `-Z`).
#[must_use]
pub fn player_model_local_transform() -> Transform {
    Transform::from_xyz(0.0, -(CHARACTER_HALF_HEIGHT + SKIN_WIDTH), 0.0)
        .with_rotation(Quat::from_rotation_y(std::f32::consts::PI))
}

/// Shared handles and compiled 2-layer `AnimationGraph` for all playable character rigs.
#[derive(Resource, Debug)]
pub struct PlayerCharacterAssets {
    pub gltf: Handle<Gltf>,
    pub scene: Handle<WorldAsset>,
    pub graph: Option<Handle<AnimationGraph>>,
    pub nodes: Option<PlayerAnimNodes>,
    pub masks_initialized: bool,
}

/// Logical clip identifiers shared between pure animation decision logic and the Bevy `AnimationGraph`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimClipKey {
    Idle,
    CombatIdle,
    Walk,
    Jog,
    JumpStart,
    JumpLoop,
    JumpLand,
    SwordAttack,
    SpellEnter,
    SpellIdle,
    SpellShoot,
    HitChest,
    Death,
}

/// Lower-body (`pelvis` + legs) clip node indices under the upper-body-masked blend branch.
#[derive(Debug, Clone, Copy)]
pub struct LowerAnimNodes {
    pub idle: AnimationNodeIndex,
    pub combat_idle: AnimationNodeIndex,
    pub walk: AnimationNodeIndex,
    pub jog: AnimationNodeIndex,
    pub jump_start: AnimationNodeIndex,
    pub jump_loop: AnimationNodeIndex,
    pub jump_land: AnimationNodeIndex,
    pub sword_attack: AnimationNodeIndex,
    pub death: AnimationNodeIndex,
}

impl LowerAnimNodes {
    #[must_use]
    pub fn node(&self, key: AnimClipKey) -> AnimationNodeIndex {
        match key {
            AnimClipKey::Idle => self.idle,
            AnimClipKey::CombatIdle => self.combat_idle,
            AnimClipKey::Walk => self.walk,
            AnimClipKey::Jog => self.jog,
            AnimClipKey::JumpStart => self.jump_start,
            AnimClipKey::JumpLoop => self.jump_loop,
            AnimClipKey::JumpLand => self.jump_land,
            AnimClipKey::SwordAttack => self.sword_attack,
            AnimClipKey::Death => self.death,
            // Upper-only clips never play on the lower layer; fall back safely to idle.
            AnimClipKey::SpellEnter
            | AnimClipKey::SpellIdle
            | AnimClipKey::SpellShoot
            | AnimClipKey::HitChest => self.idle,
        }
    }
}

/// Upper-body (`spine_01` + torso/arms/head) clip node indices under the lower-body-masked branch.
#[derive(Debug, Clone, Copy)]
pub struct UpperAnimNodes {
    pub idle: AnimationNodeIndex,
    pub combat_idle: AnimationNodeIndex,
    pub walk: AnimationNodeIndex,
    pub jog: AnimationNodeIndex,
    pub jump_start: AnimationNodeIndex,
    pub jump_loop: AnimationNodeIndex,
    pub jump_land: AnimationNodeIndex,
    pub sword_attack: AnimationNodeIndex,
    pub spell_enter: AnimationNodeIndex,
    pub spell_idle: AnimationNodeIndex,
    pub spell_shoot: AnimationNodeIndex,
    pub hit_chest: AnimationNodeIndex,
    pub death: AnimationNodeIndex,
}

impl UpperAnimNodes {
    #[must_use]
    pub fn node(&self, key: AnimClipKey) -> AnimationNodeIndex {
        match key {
            AnimClipKey::Idle => self.idle,
            AnimClipKey::CombatIdle => self.combat_idle,
            AnimClipKey::Walk => self.walk,
            AnimClipKey::Jog => self.jog,
            AnimClipKey::JumpStart => self.jump_start,
            AnimClipKey::JumpLoop => self.jump_loop,
            AnimClipKey::JumpLand => self.jump_land,
            AnimClipKey::SwordAttack => self.sword_attack,
            AnimClipKey::SpellEnter => self.spell_enter,
            AnimClipKey::SpellIdle => self.spell_idle,
            AnimClipKey::SpellShoot => self.spell_shoot,
            AnimClipKey::HitChest => self.hit_chest,
            AnimClipKey::Death => self.death,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PlayerAnimNodes {
    pub lower: LowerAnimNodes,
    pub upper: UpperAnimNodes,
}

/// Placed on a spawned `WorldAssetRoot` child until its scene hierarchy finishes instantiating
/// and its `AnimationPlayer` + materials are bound.
#[derive(Component, Debug, Clone, Copy)]
pub struct PendingPlayerRigSetup {
    pub sim_entity: Entity,
    pub color_rgba: [f32; 4],
}

/// One-shot upper-body combat animation trigger with priority ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpperActionKind {
    HitChest,
    SpellShoot,
    SwordAttack,
}

impl UpperActionKind {
    #[must_use]
    const fn priority(self) -> u8 {
        match self {
            Self::HitChest => 1,
            Self::SpellShoot => 2,
            Self::SwordAttack => 3,
        }
    }

    #[must_use]
    const fn duration_secs(self) -> f32 {
        match self {
            Self::HitChest => HIT_FLINCH_OVERLAY_SECS,
            Self::SpellShoot => SPELL_SHOOT_OVERLAY_SECS,
            Self::SwordAttack => SWORD_ATTACK_OVERLAY_SECS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveUpperAction {
    pub kind: UpperActionKind,
    pub remaining_secs: f32,
    pub needs_restart: bool,
}

/// Single-layer smooth cross-fade manager operating on a disjoint subset of `AnimationNodeIndex`es
/// inside a shared `AnimationPlayer`, enabling independent lower-body and upper-body transitions.
#[derive(Debug, Default, Clone)]
pub struct LayerCrossfade {
    active: Option<AnimationNodeIndex>,
    fading: Vec<(AnimationNodeIndex, f32, f32)>,
}

impl LayerCrossfade {
    /// Transitions this layer toward `target_node` over `fade_secs`.
    /// When already playing `target_node` and `!force_restart`, updates playback speed in place
    /// without restarting the clip.
    pub fn play(
        &mut self,
        player: &mut AnimationPlayer,
        target_node: AnimationNodeIndex,
        fade_secs: f32,
        repeat: RepeatAnimation,
        speed: f32,
        force_restart: bool,
    ) -> bool {
        let switched = self.active != Some(target_node) || force_restart;
        if !switched {
            if let Some(anim) = player.animation_mut(target_node) {
                anim.set_speed(speed).set_repeat(repeat);
            }
            return false;
        }

        if let Some(old_node) = self.active.replace(target_node)
            && old_node != target_node
        {
            if fade_secs <= 1e-4 {
                player.stop(old_node);
            } else if let Some(old_anim) = player.animation(old_node) {
                let start_weight = old_anim.weight();
                if start_weight > 0.0 {
                    self.fading.retain(|(n, _, _)| *n != old_node);
                    self.fading
                        .push((old_node, start_weight, 1.0 / fade_secs.max(1e-4)));
                } else {
                    player.stop(old_node);
                }
            }
        }

        // Cancel any in-flight fade-out for the newly active clip so it isn't stopped.
        self.fading.retain(|(n, _, _)| *n != target_node);

        let initial_weight = if self.fading.is_empty() { 1.0 } else { 0.0 };
        let active_anim = player.start(target_node);
        active_anim
            .set_repeat(repeat)
            .set_speed(speed)
            .set_weight(initial_weight);
        if force_restart {
            active_anim.replay();
        }
        true
    }

    /// Advances all fading clips using greedy-layer weight normalization and stops expired clips.
    pub fn advance(&mut self, player: &mut AnimationPlayer, dt: f32) {
        let mut remaining_weight = 1.0_f32;
        for (node, weight, rate) in self.fading.iter_mut().rev() {
            *weight = (*weight - *rate * dt).max(0.0);
            if let Some(anim) = player.animation_mut(*node) {
                let applied = *weight * remaining_weight;
                anim.set_weight(applied);
                remaining_weight = (remaining_weight - applied).max(0.0);
            }
        }

        if let Some(active_node) = self.active
            && let Some(anim) = player.animation_mut(active_node)
        {
            anim.set_weight(remaining_weight);
        }

        self.fading.retain(|(node, weight, _)| {
            if *weight <= 0.0 {
                player.stop(*node);
                false
            } else {
                true
            }
        });
    }

    #[must_use]
    pub const fn active_node(&self) -> Option<AnimationNodeIndex> {
        self.active
    }
}

/// Per-character animation state machine component attached directly onto the spawned
/// `AnimationPlayer` entity inside each playable character's glTF rig.
#[derive(Component, Debug)]
pub struct PlayerAnimController {
    pub sim_entity: Entity,
    pub lower: LayerCrossfade,
    pub upper: LayerCrossfade,
    pub was_grounded: bool,
    pub was_alive: bool,
    pub was_upper_synced: bool,
    pub airborne_secs: f32,
    pub land_timer_secs: f32,
    pub cast_elapsed_secs: f32,
    pub action_overlay: Option<ActiveUpperAction>,
}

impl PlayerAnimController {
    #[must_use]
    pub fn new(sim_entity: Entity) -> Self {
        Self {
            sim_entity,
            lower: LayerCrossfade::default(),
            upper: LayerCrossfade::default(),
            was_grounded: true,
            was_alive: true,
            was_upper_synced: true,
            airborne_secs: 0.0,
            land_timer_secs: 0.0,
            cast_elapsed_secs: 0.0,
            action_overlay: None,
        }
    }

    /// Requests an upper-body combat action overlay, respecting action priority and allowing
    /// repeated attacks/shots to re-trigger cleanly.
    pub fn trigger_action(&mut self, kind: UpperActionKind, is_casting: bool) {
        if kind == UpperActionKind::HitChest && is_casting {
            return;
        }
        if let Some(current) = self.action_overlay
            && current.kind.priority() > kind.priority()
        {
            return;
        }
        self.action_overlay = Some(ActiveUpperAction {
            kind,
            remaining_secs: kind.duration_secs(),
            needs_restart: true,
        });
    }
}

/// Marker added once a replicated projectile has triggered its caster's shoot animation.
#[derive(Component)]
struct ProjectileAnimTriggered;

/// Pure input snapshot for `decide_player_animation` (unit-testable without Bevy worlds/assets).
#[derive(Debug, Clone, Copy)]
pub struct PlayerAnimInput {
    pub alive: bool,
    pub in_combat: bool,
    pub grounded: bool,
    pub velocity: Vec3,
    pub yaw: f32,
    pub is_casting: bool,
    pub cast_elapsed_secs: f32,
    pub airborne_secs: f32,
    pub land_timer_secs: f32,
    pub action_overlay: Option<ActiveUpperAction>,
}

/// Desired animation playback parameters for one layer (lower or upper body).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerTarget {
    pub clip: AnimClipKey,
    pub repeat: RepeatAnimation,
    pub speed: f32,
    pub fade_secs: f32,
    pub force_restart: bool,
}

/// Resolved target animation state for both body layers on a single frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DesiredAnimState {
    pub lower: LayerTarget,
    pub upper: LayerTarget,
    /// `true` when the upper body mirrors the lower body's locomotion clip and should stay in phase.
    pub upper_synced_to_lower: bool,
}

/// Pure, deterministic decision function mapping simulation + combat state into lower-body and
/// upper-body animation targets (enabling cast-while-moving, run-and-cleave, backpedal reversal,
/// jump/land arcs, and full-body death).
#[must_use]
pub fn decide_player_animation(input: &PlayerAnimInput) -> DesiredAnimState {
    if !input.alive {
        let death = LayerTarget {
            clip: AnimClipKey::Death,
            repeat: RepeatAnimation::Never,
            speed: 1.0,
            fade_secs: 0.15,
            force_restart: false,
        };
        return DesiredAnimState {
            lower: death,
            upper: death,
            upper_synced_to_lower: true,
        };
    }

    let horiz_vel = Vec3::new(input.velocity.x, 0.0, input.velocity.z);
    let horiz_speed = horiz_vel.length();
    let is_moving = horiz_speed > MOVE_SPEED_THRESHOLD;

    // 1. Lower-body locomotion state.
    let lower = if !input.grounded {
        if input.velocity.y > 0.5 && input.airborne_secs < JUMP_START_WINDOW_SECS {
            LayerTarget {
                clip: AnimClipKey::JumpStart,
                repeat: RepeatAnimation::Never,
                speed: 1.4,
                fade_secs: 0.08,
                force_restart: false,
            }
        } else {
            LayerTarget {
                clip: AnimClipKey::JumpLoop,
                repeat: RepeatAnimation::Forever,
                speed: 1.0,
                fade_secs: 0.14,
                force_restart: false,
            }
        }
    } else if is_moving {
        let forward = forward_from_yaw(input.yaw);
        let forward_dot = (horiz_vel / horiz_speed).dot(forward);
        let dir_sign = if forward_dot < BACKPEDAL_DOT_THRESHOLD {
            -1.0
        } else {
            1.0
        };
        if horiz_speed < WALK_TO_JOG_THRESHOLD {
            LayerTarget {
                clip: AnimClipKey::Walk,
                repeat: RepeatAnimation::Forever,
                speed: dir_sign * (horiz_speed / WALK_NATURAL_SPEED).clamp(0.75, 1.8),
                fade_secs: 0.14,
                force_restart: false,
            }
        } else {
            LayerTarget {
                clip: AnimClipKey::Jog,
                repeat: RepeatAnimation::Forever,
                speed: dir_sign * (horiz_speed / JOG_NATURAL_SPEED).clamp(0.75, 1.45),
                fade_secs: 0.14,
                force_restart: false,
            }
        }
    } else if input.land_timer_secs > 0.0 {
        LayerTarget {
            clip: AnimClipKey::JumpLand,
            repeat: RepeatAnimation::Never,
            speed: 1.6,
            fade_secs: 0.06,
            force_restart: false,
        }
    } else if let Some(overlay) = input.action_overlay
        && overlay.kind == UpperActionKind::SwordAttack
    {
        // Stationary melee cleave uses full-body stance for maximum impact.
        LayerTarget {
            clip: AnimClipKey::SwordAttack,
            repeat: RepeatAnimation::Never,
            speed: 1.9,
            fade_secs: 0.08,
            force_restart: overlay.needs_restart,
        }
    } else if input.in_combat {
        LayerTarget {
            clip: AnimClipKey::CombatIdle,
            repeat: RepeatAnimation::Forever,
            speed: 1.0,
            fade_secs: 0.20,
            force_restart: false,
        }
    } else {
        LayerTarget {
            clip: AnimClipKey::Idle,
            repeat: RepeatAnimation::Forever,
            speed: 1.0,
            fade_secs: 0.20,
            force_restart: false,
        }
    };

    // 2. Upper-body combat/cast layer (overrides upper body cleanly while legs keep running).
    if let Some(overlay) = input.action_overlay {
        let upper = match overlay.kind {
            UpperActionKind::SwordAttack => LayerTarget {
                clip: AnimClipKey::SwordAttack,
                repeat: RepeatAnimation::Never,
                speed: 1.9,
                fade_secs: 0.07,
                force_restart: overlay.needs_restart,
            },
            UpperActionKind::SpellShoot => LayerTarget {
                clip: AnimClipKey::SpellShoot,
                repeat: RepeatAnimation::Never,
                speed: 1.25,
                fade_secs: 0.07,
                force_restart: overlay.needs_restart,
            },
            UpperActionKind::HitChest => LayerTarget {
                clip: AnimClipKey::HitChest,
                repeat: RepeatAnimation::Never,
                speed: 1.1,
                fade_secs: 0.06,
                force_restart: overlay.needs_restart,
            },
        };
        let synced = upper.clip == lower.clip;
        return DesiredAnimState {
            lower,
            upper,
            upper_synced_to_lower: synced,
        };
    }

    if input.is_casting {
        let upper = if input.cast_elapsed_secs < SPELL_ENTER_WINDOW_SECS {
            LayerTarget {
                clip: AnimClipKey::SpellEnter,
                repeat: RepeatAnimation::Never,
                speed: 1.6,
                fade_secs: 0.10,
                force_restart: false,
            }
        } else {
            LayerTarget {
                clip: AnimClipKey::SpellIdle,
                repeat: RepeatAnimation::Forever,
                speed: 1.0,
                fade_secs: 0.14,
                force_restart: false,
            }
        };
        return DesiredAnimState {
            lower,
            upper,
            upper_synced_to_lower: false,
        };
    }

    DesiredAnimState {
        lower,
        upper: lower,
        upper_synced_to_lower: true,
    }
}

/// Loads `UAL1_Standard.glb`, builds its masked 2-layer `AnimationGraph`, initializes spawned
/// player rigs, and drives locomotion + combat animations for both local and remote players.
pub struct PlayerAnimationPlugin;

impl Plugin for PlayerAnimationPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, load_player_character_assets)
            .add_systems(
                Update,
                (
                    prepare_player_animation_graph,
                    initialize_pending_player_rigs,
                    collect_combat_anim_triggers,
                    drive_player_animations,
                )
                    .chain()
                    .after(CharacterVisualSet),
            );
    }
}

fn load_player_character_assets(mut commands: Commands, asset_server: Res<AssetServer>) {
    let gltf = asset_server.load(PLAYER_CHARACTER_MODEL_ASSET);
    let scene =
        asset_server.load(GltfAssetLabel::Scene(0).from_asset(PLAYER_CHARACTER_MODEL_ASSET));
    commands.insert_resource(PlayerCharacterAssets {
        gltf,
        scene,
        graph: None,
        nodes: None,
        masks_initialized: false,
    });
}

fn named_clip(gltf: &Gltf, name: &str, fallback: &Handle<AnimationClip>) -> Handle<AnimationClip> {
    if let Some(handle) = gltf.named_animations.get(name) {
        handle.clone()
    } else {
        warn!(
            clip = name,
            asset = PLAYER_CHARACTER_MODEL_ASSET,
            "missing named animation clip in character glTF; using fallback clip"
        );
        fallback.clone()
    }
}

fn prepare_player_animation_graph(
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut player_assets: ResMut<PlayerCharacterAssets>,
) {
    if player_assets.graph.is_some() {
        return;
    }
    let Some(gltf) = gltfs.get(&player_assets.gltf) else {
        return;
    };

    let Some(fallback_clip) = gltf
        .named_animations
        .get("Idle_Loop")
        .or_else(|| gltf.animations.first())
    else {
        warn!(
            asset = PLAYER_CHARACTER_MODEL_ASSET,
            "character glTF contains no animations"
        );
        return;
    };

    let idle_clip = named_clip(gltf, "Idle_Loop", fallback_clip);
    let combat_idle_clip = named_clip(gltf, "Sword_Idle", &idle_clip);
    let walk_clip = named_clip(gltf, "Walk_Loop", &idle_clip);
    let jog_clip = named_clip(gltf, "Jog_Fwd_Loop", &walk_clip);
    let jump_start_clip = named_clip(gltf, "Jump_Start", &idle_clip);
    let jump_loop_clip = named_clip(gltf, "Jump_Loop", &jump_start_clip);
    let jump_land_clip = named_clip(gltf, "Jump_Land", &idle_clip);
    let sword_attack_clip = named_clip(gltf, "Sword_Attack", &idle_clip);
    let spell_enter_clip = named_clip(gltf, "Spell_Simple_Enter", &idle_clip);
    let spell_idle_clip = named_clip(gltf, "Spell_Simple_Idle_Loop", &idle_clip);
    let spell_shoot_clip = named_clip(gltf, "Spell_Simple_Shoot", &idle_clip);
    let hit_chest_clip = named_clip(gltf, "Hit_Chest", &idle_clip);
    let death_clip = named_clip(gltf, "Death01", &idle_clip);

    let mut graph = AnimationGraph::new();
    let lower_branch = graph.add_blend_with_mask(1 << MASK_GROUP_UPPER_BODY, 1.0, graph.root);
    let upper_branch = graph.add_blend_with_mask(1 << MASK_GROUP_LOWER_BODY, 1.0, graph.root);

    let lower = LowerAnimNodes {
        idle: graph.add_clip(idle_clip.clone(), 1.0, lower_branch),
        combat_idle: graph.add_clip(combat_idle_clip.clone(), 1.0, lower_branch),
        walk: graph.add_clip(walk_clip.clone(), 1.0, lower_branch),
        jog: graph.add_clip(jog_clip.clone(), 1.0, lower_branch),
        jump_start: graph.add_clip(jump_start_clip.clone(), 1.0, lower_branch),
        jump_loop: graph.add_clip(jump_loop_clip.clone(), 1.0, lower_branch),
        jump_land: graph.add_clip(jump_land_clip.clone(), 1.0, lower_branch),
        sword_attack: graph.add_clip(sword_attack_clip.clone(), 1.0, lower_branch),
        death: graph.add_clip(death_clip.clone(), 1.0, lower_branch),
    };

    let upper = UpperAnimNodes {
        idle: graph.add_clip(idle_clip, 1.0, upper_branch),
        combat_idle: graph.add_clip(combat_idle_clip, 1.0, upper_branch),
        walk: graph.add_clip(walk_clip, 1.0, upper_branch),
        jog: graph.add_clip(jog_clip, 1.0, upper_branch),
        jump_start: graph.add_clip(jump_start_clip, 1.0, upper_branch),
        jump_loop: graph.add_clip(jump_loop_clip, 1.0, upper_branch),
        jump_land: graph.add_clip(jump_land_clip, 1.0, upper_branch),
        sword_attack: graph.add_clip(sword_attack_clip, 1.0, upper_branch),
        spell_enter: graph.add_clip(spell_enter_clip, 1.0, upper_branch),
        spell_idle: graph.add_clip(spell_idle_clip, 1.0, upper_branch),
        spell_shoot: graph.add_clip(spell_shoot_clip, 1.0, upper_branch),
        hit_chest: graph.add_clip(hit_chest_clip, 1.0, upper_branch),
        death: graph.add_clip(death_clip, 1.0, upper_branch),
    };

    player_assets.graph = Some(graphs.add(graph));
    player_assets.nodes = Some(PlayerAnimNodes { lower, upper });
}

fn find_descendant_animation_player(
    root: Entity,
    children_query: &Query<&Children>,
    players: &Query<&mut AnimationPlayer>,
) -> Option<Entity> {
    let mut stack = vec![root];
    while let Some(entity) = stack.pop() {
        if players.contains(entity) {
            return Some(entity);
        }
        if let Ok(children) = children_query.get(entity) {
            stack.extend(children.iter());
        }
    }
    None
}

/// Partitions every `AnimationTargetId` under `root` into upper-body (`spine_01` subtree) and
/// lower-body (everything else) mask groups on the shared `AnimationGraph`.
fn register_body_mask_groups(
    root: Entity,
    graph: &mut AnimationGraph,
    children_query: &Query<&Children>,
    names: &Query<&Name>,
    targets: &Query<&AnimationTargetId>,
) -> (usize, usize) {
    let mut upper_count = 0usize;
    let mut lower_count = 0usize;
    let mut stack = vec![(root, false)];

    while let Some((entity, mut is_upper)) = stack.pop() {
        if !is_upper
            && names
                .get(entity)
                .is_ok_and(|n| n.as_str() == UPPER_BODY_ROOT_BONE)
        {
            is_upper = true;
        }

        if let Ok(target_id) = targets.get(entity) {
            let group = if is_upper {
                upper_count += 1;
                MASK_GROUP_UPPER_BODY
            } else {
                lower_count += 1;
                MASK_GROUP_LOWER_BODY
            };
            graph.add_target_to_mask_group(*target_id, group);
        }

        if let Ok(children) = children_query.get(entity) {
            for child in children.iter() {
                stack.push((child, is_upper));
            }
        }
    }

    (upper_count, lower_count)
}

#[allow(clippy::too_many_arguments)]
fn initialize_pending_player_rigs(
    mut commands: Commands,
    mut player_assets: ResMut<PlayerCharacterAssets>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    pending_rigs: Query<(Entity, &PendingPlayerRigSetup)>,
    children_query: Query<&Children>,
    names: Query<&Name>,
    targets: Query<&AnimationTargetId>,
    mut players: Query<&mut AnimationPlayer>,
    mut mesh_materials: Query<&mut MeshMaterial3d<StandardMaterial>>,
) {
    let (Some(graph_handle), Some(nodes)) = (player_assets.graph.clone(), player_assets.nodes)
    else {
        return;
    };

    for (model_root, pending) in &pending_rigs {
        let Some(player_entity) =
            find_descendant_animation_player(model_root, &children_query, &players)
        else {
            continue;
        };

        if !player_assets.masks_initialized
            && let Some(mut graph) = graphs.get_mut(&graph_handle)
        {
            let (upper_count, lower_count) = register_body_mask_groups(
                model_root,
                &mut graph,
                &children_query,
                &names,
                &targets,
            );
            if upper_count > 0 && lower_count > 0 {
                player_assets.masks_initialized = true;
            }
        }

        // Tint primary armor panels (`Mannequin.0` / `M_Main`) with this player's palette color
        // and harmonize joint accents (`Mannequin.1` / `M_Joints`) so multiple players stand out.
        let [r, g, b, a] = pending.color_rgba;
        let mut stack = vec![model_root];
        while let Some(entity) = stack.pop() {
            if let Ok(mut mat_handle) = mesh_materials.get_mut(entity) {
                let is_joints = names.get(entity).is_ok_and(|n| n.as_str().ends_with(".1"));
                let mut mat = materials.get(&mat_handle.0).cloned().unwrap_or_default();
                if is_joints {
                    mat.base_color =
                        Color::srgba(r * 0.25 + 0.08, g * 0.25 + 0.08, b * 0.25 + 0.08, a);
                } else {
                    mat.base_color = Color::srgba(r, g, b, a);
                }
                mat_handle.0 = materials.add(mat);
            }
            if let Ok(children) = children_query.get(entity) {
                stack.extend(children.iter());
            }
        }

        let mut controller = PlayerAnimController::new(pending.sim_entity);
        if let Ok(mut player) = players.get_mut(player_entity) {
            controller.lower.play(
                &mut player,
                nodes.lower.idle,
                0.0,
                RepeatAnimation::Forever,
                1.0,
                false,
            );
            controller.upper.play(
                &mut player,
                nodes.upper.idle,
                0.0,
                RepeatAnimation::Forever,
                1.0,
                false,
            );
        }

        commands
            .entity(player_entity)
            .insert((AnimationGraphHandle(graph_handle.clone()), controller));
        commands
            .entity(model_root)
            .remove::<PendingPlayerRigSetup>();
    }
}

type NewProjectileFilter = (With<Interpolated>, Without<ProjectileAnimTriggered>);

fn collect_combat_anim_triggers(
    mut commands: Commands,
    mut events: MessageReader<IncomingCombatEvent>,
    new_projectiles: Query<(Entity, &ProjectileState), NewProjectileFilter>,
    sim_units: Query<(&NetEntityId, Option<&CastState>)>,
    mut controllers: Query<&mut PlayerAnimController>,
) {
    let has_events = !events.is_empty();
    let has_projectiles = !new_projectiles.is_empty();
    if !has_events && !has_projectiles {
        return;
    }

    let mut triggers: Vec<(EntityId, UpperActionKind)> = Vec::new();

    for IncomingCombatEvent(ev) in events.read() {
        match ev.kind {
            CombatEventKind::MeleeCleave { caster, .. } => {
                triggers.push((caster, UpperActionKind::SwordAttack));
            }
            CombatEventKind::GroundAoeBurst { caster, .. } => {
                triggers.push((caster, UpperActionKind::SpellShoot));
            }
            CombatEventKind::AbilityHit {
                target,
                is_heal: false,
                ..
            }
            | CombatEventKind::NpcMeleeHit { target, .. } => {
                triggers.push((target, UpperActionKind::HitChest));
            }
            CombatEventKind::AbilityHit { is_heal: true, .. }
            | CombatEventKind::ProjectileImpact { .. }
            | CombatEventKind::CastInterrupted { .. }
            | CombatEventKind::UnitDied { .. }
            | CombatEventKind::UnitRespawned { .. } => {}
        }
    }

    for (proj_entity, proj) in &new_projectiles {
        triggers.push((proj.owner_id, UpperActionKind::SpellShoot));
        commands.entity(proj_entity).insert(ProjectileAnimTriggered);
    }

    if triggers.is_empty() {
        return;
    }

    let mut net_id_to_sim: HashMap<EntityId, (Entity, bool)> = HashMap::new();
    for controller in &controllers {
        if let Ok((net_id, cast)) = sim_units.get(controller.sim_entity) {
            net_id_to_sim.insert(
                net_id.0,
                (controller.sim_entity, cast.is_some_and(|c| c.0.is_some())),
            );
        }
    }

    for (target_net_id, action) in triggers {
        let Some(&(sim_entity, is_casting)) = net_id_to_sim.get(&target_net_id) else {
            continue;
        };
        for mut controller in &mut controllers {
            if controller.sim_entity == sim_entity {
                controller.trigger_action(action, is_casting);
            }
        }
    }
}

fn drive_player_animations(
    time: Res<Time>,
    player_assets: Res<PlayerCharacterAssets>,
    sim_units: Query<(&CharacterState, Option<&CombatVitals>, Option<&CastState>)>,
    mut controllers: Query<(&mut PlayerAnimController, &mut AnimationPlayer)>,
) {
    let Some(nodes) = player_assets.nodes else {
        return;
    };
    let dt = time.delta_secs();

    for (mut ctrl, mut player) in &mut controllers {
        let Ok((state, vitals, cast)) = sim_units.get(ctrl.sim_entity) else {
            continue;
        };

        let alive = vitals.is_none_or(|v| v.alive);
        let in_combat = vitals.is_some_and(|v| v.in_combat);
        let is_casting = cast.is_some_and(|c| c.0.is_some());
        let horiz_speed = Vec2::new(state.velocity.x, state.velocity.z).length();

        if !alive {
            ctrl.action_overlay = None;
            ctrl.land_timer_secs = 0.0;
            ctrl.cast_elapsed_secs = 0.0;
            ctrl.airborne_secs = 0.0;
        } else {
            if !state.grounded {
                ctrl.airborne_secs += dt;
                ctrl.land_timer_secs = 0.0;
            } else {
                if !ctrl.was_grounded && ctrl.airborne_secs >= LAND_MIN_AIRTIME_SECS {
                    ctrl.land_timer_secs = LAND_RECOVERY_SECS;
                } else {
                    ctrl.land_timer_secs = (ctrl.land_timer_secs - dt).max(0.0);
                }
                if horiz_speed > MOVE_SPEED_THRESHOLD {
                    ctrl.land_timer_secs = 0.0;
                }
                ctrl.airborne_secs = 0.0;
            }

            if is_casting {
                ctrl.cast_elapsed_secs += dt;
            } else {
                ctrl.cast_elapsed_secs = 0.0;
            }

            if let Some(ref mut overlay) = ctrl.action_overlay {
                overlay.remaining_secs -= dt;
                if overlay.remaining_secs <= 0.0 {
                    ctrl.action_overlay = None;
                }
            }
        }

        let input = PlayerAnimInput {
            alive,
            in_combat,
            grounded: state.grounded,
            velocity: state.velocity,
            yaw: state.yaw,
            is_casting,
            cast_elapsed_secs: ctrl.cast_elapsed_secs,
            airborne_secs: ctrl.airborne_secs,
            land_timer_secs: ctrl.land_timer_secs,
            action_overlay: ctrl.action_overlay,
        };

        let desired = decide_player_animation(&input);

        // Clear one-shot restart flag now that `decide_player_animation` has consumed it.
        if let Some(ref mut overlay) = ctrl.action_overlay {
            overlay.needs_restart = false;
        }

        let lower_node = nodes.lower.node(desired.lower.clip);
        let upper_node = nodes.upper.node(desired.upper.clip);

        // Restart `Death01` cleanly when transitioning from alive -> dead.
        let force_death_restart = !alive && ctrl.was_alive;

        ctrl.lower.play(
            &mut player,
            lower_node,
            desired.lower.fade_secs,
            desired.lower.repeat,
            desired.lower.speed,
            desired.lower.force_restart || force_death_restart,
        );
        let upper_switched = ctrl.upper.play(
            &mut player,
            upper_node,
            desired.upper.fade_secs,
            desired.upper.repeat,
            desired.upper.speed,
            desired.upper.force_restart || force_death_restart,
        );

        // When upper body returns to mirroring locomotion, sync its phase with the lower body
        // so arms immediately match the legs' stride phase without drifting out of sync.
        if desired.upper_synced_to_lower
            && (upper_switched || !ctrl.was_upper_synced)
            && let Some(lower_seek) = player.animation(lower_node).map(|a| a.seek_time())
            && let Some(upper_anim) = player.animation_mut(upper_node)
        {
            upper_anim.set_seek_time(lower_seek);
        }

        ctrl.lower.advance(&mut player, dt);
        ctrl.upper.advance(&mut player, dt);
        ctrl.was_grounded = state.grounded;
        ctrl.was_alive = alive;
        ctrl.was_upper_synced = desired.upper_synced_to_lower;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use bevy::animation::AnimationPlugin;
    use bevy::asset::LoadState;
    use bevy::gltf::GltfPlugin;
    use bevy::image::ImagePlugin;
    use bevy::mesh::MeshPlugin;
    use bevy::world_serialization::WorldSerializationPlugin;

    fn base_input() -> PlayerAnimInput {
        PlayerAnimInput {
            alive: true,
            in_combat: false,
            grounded: true,
            velocity: Vec3::ZERO,
            yaw: 0.0,
            is_casting: false,
            cast_elapsed_secs: 0.0,
            airborne_secs: 0.0,
            land_timer_secs: 0.0,
            action_overlay: None,
        }
    }

    #[test]
    fn idle_and_combat_idle_select_distinct_clips() {
        let ooc = decide_player_animation(&base_input());
        assert_eq!(ooc.lower.clip, AnimClipKey::Idle);
        assert_eq!(ooc.upper.clip, AnimClipKey::Idle);
        assert!(ooc.upper_synced_to_lower);

        let mut combat_in = base_input();
        combat_in.in_combat = true;
        let combat = decide_player_animation(&combat_in);
        assert_eq!(combat.lower.clip, AnimClipKey::CombatIdle);
        assert_eq!(combat.upper.clip, AnimClipKey::CombatIdle);
    }

    #[test]
    fn movement_selects_walk_jog_and_reverses_when_backpedaling() {
        let mut walk_in = base_input();
        walk_in.velocity = Vec3::new(0.0, 0.0, -1.5); // -Z is forward at yaw=0
        let walk = decide_player_animation(&walk_in);
        assert_eq!(walk.lower.clip, AnimClipKey::Walk);
        assert!(walk.lower.speed > 0.0);

        let mut jog_in = base_input();
        jog_in.velocity = Vec3::new(0.0, 0.0, -7.0);
        let jog = decide_player_animation(&jog_in);
        assert_eq!(jog.lower.clip, AnimClipKey::Jog);
        assert!(jog.lower.speed > 1.0);

        // Moving +Z while facing -Z (yaw=0) is backpedaling -> reverse playback speed.
        let mut back_in = base_input();
        back_in.velocity = Vec3::new(0.0, 0.0, 5.0);
        let back = decide_player_animation(&back_in);
        assert_eq!(back.lower.clip, AnimClipKey::Jog);
        assert!(back.lower.speed < 0.0);
    }

    #[test]
    fn cast_while_moving_splits_upper_spell_from_lower_jog() {
        let mut input = base_input();
        input.velocity = Vec3::new(0.0, 0.0, -4.55); // 0.65 * RUN_SPEED
        input.is_casting = true;
        input.cast_elapsed_secs = 0.05;

        let enter = decide_player_animation(&input);
        assert_eq!(enter.lower.clip, AnimClipKey::Jog);
        assert_eq!(enter.upper.clip, AnimClipKey::SpellEnter);
        assert!(!enter.upper_synced_to_lower);

        input.cast_elapsed_secs = 0.5;
        let hold = decide_player_animation(&input);
        assert_eq!(hold.lower.clip, AnimClipKey::Jog);
        assert_eq!(hold.upper.clip, AnimClipKey::SpellIdle);
        assert!(!hold.upper_synced_to_lower);
    }

    #[test]
    fn melee_cleave_is_full_body_when_stationary_and_upper_only_while_running() {
        let cleave_overlay = Some(ActiveUpperAction {
            kind: UpperActionKind::SwordAttack,
            remaining_secs: 0.6,
            needs_restart: true,
        });

        let mut stationary = base_input();
        stationary.action_overlay = cleave_overlay;
        let stat_out = decide_player_animation(&stationary);
        assert_eq!(stat_out.lower.clip, AnimClipKey::SwordAttack);
        assert_eq!(stat_out.upper.clip, AnimClipKey::SwordAttack);
        assert!(stat_out.upper_synced_to_lower);

        let mut moving = base_input();
        moving.velocity = Vec3::new(0.0, 0.0, -7.0);
        moving.action_overlay = cleave_overlay;
        let move_out = decide_player_animation(&moving);
        assert_eq!(move_out.lower.clip, AnimClipKey::Jog);
        assert_eq!(move_out.upper.clip, AnimClipKey::SwordAttack);
        assert!(!move_out.upper_synced_to_lower);
    }

    #[test]
    fn jump_airborne_land_and_death_transitions() {
        let mut jump_up = base_input();
        jump_up.grounded = false;
        jump_up.velocity = Vec3::new(0.0, 7.5, 0.0);
        jump_up.airborne_secs = 0.05;
        assert_eq!(
            decide_player_animation(&jump_up).lower.clip,
            AnimClipKey::JumpStart
        );

        jump_up.velocity.y = -2.0;
        jump_up.airborne_secs = 0.35;
        assert_eq!(
            decide_player_animation(&jump_up).lower.clip,
            AnimClipKey::JumpLoop
        );

        let mut land = base_input();
        land.land_timer_secs = 0.25;
        assert_eq!(
            decide_player_animation(&land).lower.clip,
            AnimClipKey::JumpLand
        );

        let mut dead = base_input();
        dead.alive = false;
        dead.is_casting = true;
        let dead_out = decide_player_animation(&dead);
        assert_eq!(dead_out.lower.clip, AnimClipKey::Death);
        assert_eq!(dead_out.upper.clip, AnimClipKey::Death);
        assert_eq!(dead_out.lower.repeat, RepeatAnimation::Never);
    }

    #[test]
    fn layer_crossfade_blends_weights_and_stops_expired_clip() {
        let mut player = AnimationPlayer::default();
        let mut fade = LayerCrossfade::default();
        let n0 = AnimationNodeIndex::new(1);
        let n1 = AnimationNodeIndex::new(2);

        fade.play(&mut player, n0, 0.0, RepeatAnimation::Forever, 1.0, false);
        assert_eq!(player.animation(n0).unwrap().weight(), 1.0);

        fade.play(&mut player, n1, 0.2, RepeatAnimation::Forever, 1.0, false);
        fade.advance(&mut player, 0.1);
        let w0 = player.animation(n0).unwrap().weight();
        let w1 = player.animation(n1).unwrap().weight();
        assert!((w0 - 0.5).abs() < 1e-4, "expected w0=0.5, got {w0}");
        assert!((w1 - 0.5).abs() < 1e-4, "expected w1=0.5, got {w1}");

        fade.advance(&mut player, 0.15);
        assert!(
            player.animation(n0).is_none(),
            "expired clip must be stopped"
        );
        assert!((player.animation(n1).unwrap().weight() - 1.0).abs() < 1e-4);
    }

    #[test]
    fn player_glb_loads_required_animations_and_builds_masked_rig() {
        let assets_dir = mmo_sim::resolve_assets_dir();
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin {
                file_path: assets_dir.to_string_lossy().into_owned(),
                ..default()
            },
            WorldSerializationPlugin,
            MeshPlugin,
            ImagePlugin::default(),
            GltfPlugin::default(),
            AnimationPlugin,
        ))
        .init_asset::<StandardMaterial>()
        .add_message::<IncomingCombatEvent>()
        .add_plugins(PlayerAnimationPlugin);

        app.finish();
        app.cleanup();

        let sim_entity = app
            .world_mut()
            .spawn((
                CharacterState::standing_at(0.0, 0.0, 0.0, 0.0),
                CombatVitals::player_default(),
                CastState::default(),
            ))
            .id();

        // Pump startup so `PlayerCharacterAssets` is created.
        app.update();

        let scene_handle = app
            .world()
            .resource::<PlayerCharacterAssets>()
            .scene
            .clone();
        let gltf_handle = app.world().resource::<PlayerCharacterAssets>().gltf.clone();

        app.world_mut().spawn((
            Name::new("TestPlayerModelRoot"),
            PendingPlayerRigSetup {
                sim_entity,
                color_rgba: [0.2, 0.6, 0.95, 1.0],
            },
            WorldAssetRoot(scene_handle),
            player_model_local_transform(),
        ));

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.update();
            let gltf_state = app
                .world()
                .resource::<AssetServer>()
                .get_load_state(gltf_handle.id());
            if let Some(LoadState::Failed(err)) = gltf_state {
                panic!("failed to load {PLAYER_CHARACTER_MODEL_ASSET}: {err}");
            }
            let ready = {
                let assets = app.world().resource::<PlayerCharacterAssets>();
                assets.graph.is_some() && assets.masks_initialized
            };
            if ready {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for player glTF animation graph and rig masks (state={gltf_state:?})"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        // Verify all 13 required animation clips exist by exact name in UAL1_Standard.glb.
        let gltf = app
            .world()
            .resource::<Assets<Gltf>>()
            .get(&gltf_handle)
            .expect("loaded player Gltf asset");
        for clip_name in REQUIRED_PLAYER_CLIPS {
            assert!(
                gltf.named_animations.contains_key(clip_name),
                "missing required clip '{clip_name}' in {PLAYER_CHARACTER_MODEL_ASSET}"
            );
        }

        // Verify AnimationGraph masks cover both upper-body and lower-body bones cleanly.
        let graph_handle = app
            .world()
            .resource::<PlayerCharacterAssets>()
            .graph
            .clone()
            .expect("AnimationGraph handle");
        let graph = app
            .world()
            .resource::<Assets<AnimationGraph>>()
            .get(&graph_handle)
            .expect("compiled AnimationGraph");
        let upper_bones = graph
            .mask_groups
            .values()
            .filter(|&&m| (m & (1 << MASK_GROUP_UPPER_BODY)) != 0)
            .count();
        let lower_bones = graph
            .mask_groups
            .values()
            .filter(|&&m| (m & (1 << MASK_GROUP_LOWER_BODY)) != 0)
            .count();
        assert!(
            upper_bones >= 40,
            "expected >=40 upper-body bones from spine_01 subtree, got {upper_bones}"
        );
        assert!(
            lower_bones >= 10,
            "expected >=10 lower-body bones (pelvis + legs), got {lower_bones}"
        );

        // Verify controller attached onto the spawned AnimationPlayer and cleared PendingPlayerRigSetup.
        let mut controller_q = app.world_mut().query::<(
            &PlayerAnimController,
            &AnimationGraphHandle,
            &AnimationPlayer,
        )>();
        let controllers: Vec<_> = controller_q.iter(app.world()).collect();
        assert_eq!(
            controllers.len(),
            1,
            "expected exactly 1 initialized PlayerAnimController"
        );
        assert_eq!(controllers[0].0.sim_entity, sim_entity);
    }
}
