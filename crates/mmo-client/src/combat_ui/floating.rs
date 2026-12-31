use std::collections::HashMap;

use bevy::prelude::*;
use mmo_protocol::{CombatEventKind, CombatVitals, EntityId, Faction, NetEntityId, UnitFaction};

use crate::camera::OrbitCamera;
use crate::characters::CharacterVisual;
use crate::net::{IncomingCombatEvent, LocalPlayerEntity};

const FLOATING_BAR_WIDTH: f32 = 58.0;
const FLOATING_BAR_HEIGHT: f32 = 7.0;
const FLOATING_BAR_WORLD_OFFSET_Y: f32 = 1.38;
const FLOATING_NUMBER_DURATION: f32 = 0.85;

#[derive(Component)]
pub(super) struct FloatingHpBar {
    sim_entity: Entity,
    fill_entity: Entity,
}

#[derive(Component)]
pub(super) struct FloatingCombatNumber {
    world_pos: Vec3,
    screen_jitter_x: f32,
    elapsed: f32,
    duration: f32,
    base_rgb: [f32; 3],
}

/// Projects compact world-space HP bars above every visible, alive NPC and remote player.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn sync_floating_hp_bars(
    mut commands: Commands,
    local_player: Res<LocalPlayerEntity>,
    cameras: Query<(&Camera, &GlobalTransform), With<OrbitCamera>>,
    visuals: Query<(&CharacterVisual, &Transform, &Visibility)>,
    units: Query<(Option<&UnitFaction>, &CombatVitals)>,
    mut bars: Query<(Entity, &FloatingHpBar, &mut Node, &mut Visibility), Without<CharacterVisual>>,
    mut fill_nodes: Query<(&mut Node, &mut BackgroundColor), Without<FloatingHpBar>>,
) {
    let Ok((camera, cam_tf)) = cameras.single() else {
        return;
    };

    let mut pos_by_sim: HashMap<Entity, (Vec3, bool)> = HashMap::new();
    for (visual, tf, vis) in &visuals {
        if Some(visual.sim_entity) != local_player.0 {
            pos_by_sim.insert(
                visual.sim_entity,
                (tf.translation, *vis == Visibility::Hidden),
            );
        }
    }

    let mut existing_bars: HashMap<Entity, Entity> = HashMap::new();
    for (bar_entity, bar, mut node, mut vis) in &mut bars {
        let Some(&(world_pos, is_cutaway_hidden)) = pos_by_sim.get(&bar.sim_entity) else {
            commands.entity(bar_entity).despawn();
            continue;
        };
        let Ok((faction, vitals)) = units.get(bar.sim_entity) else {
            commands.entity(bar_entity).despawn();
            continue;
        };
        existing_bars.insert(bar.sim_entity, bar_entity);

        if !vitals.alive || is_cutaway_hidden {
            *vis = Visibility::Hidden;
            continue;
        }

        let head_world = world_pos + Vec3::Y * FLOATING_BAR_WORLD_OFFSET_Y;
        if let Ok(screen_pos) = camera.world_to_viewport(cam_tf, head_world) {
            node.left = Val::Px(screen_pos.x - FLOATING_BAR_WIDTH * 0.5);
            node.top = Val::Px(screen_pos.y - FLOATING_BAR_HEIGHT);
            *vis = Visibility::Visible;

            if let Ok((mut fill_node, mut fill_bg)) = fill_nodes.get_mut(bar.fill_entity) {
                fill_node.width = Val::Percent(vitals.hp_fraction() * 100.0);
                fill_bg.0 = match faction.map(|f| f.0) {
                    Some(Faction::HostileNpc) => Color::srgb(0.88, 0.22, 0.20),
                    Some(Faction::TrainingDummy) => Color::srgb(0.90, 0.72, 0.22),
                    _ => Color::srgb(0.24, 0.82, 0.38),
                };
            }
        } else {
            *vis = Visibility::Hidden;
        }
    }

    for &sim_entity in pos_by_sim.keys() {
        if existing_bars.contains_key(&sim_entity) || units.get(sim_entity).is_err() {
            continue;
        }
        let fill_entity = commands
            .spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.88, 0.22, 0.20)),
            ))
            .id();
        let bar_entity = commands
            .spawn((
                FloatingHpBar {
                    sim_entity,
                    fill_entity,
                },
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Px(FLOATING_BAR_WIDTH),
                    height: Val::Px(FLOATING_BAR_HEIGHT),
                    padding: UiRect::all(Val::Px(1.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.05, 0.06, 0.08, 0.84)),
                Visibility::Hidden,
            ))
            .id();
        commands.entity(bar_entity).add_child(fill_entity);
    }
}

/// Spawns popping floating combat numbers (`-42`, `+40`) above struck/healed units.
pub(super) fn spawn_floating_damage_numbers(
    mut commands: Commands,
    local_player: Res<LocalPlayerEntity>,
    mut events: MessageReader<IncomingCombatEvent>,
    units: Query<&NetEntityId>,
    visuals: Query<(&CharacterVisual, &Transform)>,
) {
    if events.is_empty() {
        return;
    }

    let local_id = local_player
        .0
        .and_then(|e| units.get(e).ok())
        .map(|id| id.0);

    let mut pos_by_id: HashMap<EntityId, Vec3> = HashMap::new();
    for (visual, tf) in &visuals {
        if let Ok(net_id) = units.get(visual.sim_entity) {
            pos_by_id.insert(net_id.0, tf.translation);
        }
    }

    for (idx, IncomingCombatEvent(ev)) in events.read().enumerate() {
        let (target_id, text_str, base_rgb, font_px) = match ev.kind {
            CombatEventKind::AbilityHit {
                target,
                amount,
                is_heal,
                ..
            } => {
                if is_heal {
                    (target, format!("+{amount}"), [0.28, 0.98, 0.46], 18.0)
                } else if Some(target) == local_id {
                    (target, format!("-{amount}"), [1.0, 0.28, 0.24], 18.0)
                } else if amount >= 30 {
                    (target, format!("-{amount}"), [1.0, 0.88, 0.26], 20.0)
                } else {
                    (target, format!("-{amount}"), [1.0, 0.96, 0.90], 17.0)
                }
            }
            CombatEventKind::NpcMeleeHit { target, amount, .. } => {
                let rgb = if Some(target) == local_id {
                    [1.0, 0.25, 0.22]
                } else {
                    [1.0, 0.65, 0.35]
                };
                (target, format!("-{amount}"), rgb, 18.0)
            }
            _ => continue,
        };

        let Some(&base_pos) = pos_by_id.get(&target_id) else {
            continue;
        };

        let jitter_slot = ((ev.tick.raw() as usize + idx * 3) % 5) as f32 - 2.0;
        let screen_jitter_x = jitter_slot * 14.0;

        commands.spawn((
            FloatingCombatNumber {
                world_pos: base_pos + Vec3::Y * 1.15,
                screen_jitter_x,
                elapsed: 0.0,
                duration: FLOATING_NUMBER_DURATION,
                base_rgb,
            },
            Node {
                position_type: PositionType::Absolute,
                ..default()
            },
            Text::new(text_str),
            TextFont {
                font_size: FontSize::Px(font_px),
                ..default()
            },
            TextColor(Color::srgba(base_rgb[0], base_rgb[1], base_rgb[2], 1.0)),
            Visibility::Hidden,
        ));
    }
}

pub(super) fn animate_floating_damage_numbers(
    mut commands: Commands,
    time: Res<Time>,
    cameras: Query<(&Camera, &GlobalTransform), With<OrbitCamera>>,
    mut numbers: Query<(
        Entity,
        &mut FloatingCombatNumber,
        &mut Node,
        &mut TextColor,
        &mut Visibility,
    )>,
) {
    let Ok((camera, cam_tf)) = cameras.single() else {
        return;
    };
    let dt = time.delta_secs();

    for (entity, mut num, mut node, mut color, mut vis) in &mut numbers {
        num.elapsed += dt;
        if num.elapsed >= num.duration {
            commands.entity(entity).despawn();
            continue;
        }
        let t = (num.elapsed / num.duration).clamp(0.0, 1.0);
        let rise_world = num.world_pos + Vec3::Y * (t * 1.35);
        let alpha = if t < 0.6 {
            1.0
        } else {
            (1.0 - (t - 0.6) / 0.4).clamp(0.0, 1.0)
        };
        color.0 = Color::srgba(num.base_rgb[0], num.base_rgb[1], num.base_rgb[2], alpha);

        if let Ok(screen_pos) = camera.world_to_viewport(cam_tf, rise_world) {
            node.left = Val::Px(screen_pos.x - 16.0 + num.screen_jitter_x);
            node.top = Val::Px(screen_pos.y - 12.0);
            *vis = Visibility::Visible;
        } else {
            *vis = Visibility::Hidden;
        }
    }
}
