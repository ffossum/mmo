use std::collections::HashMap;

use bevy::prelude::*;
use mmo_protocol::{
    AbilityId, CastState, CharacterState, CombatCooldowns, CombatEventKind, CombatVitals,
    DEFAULT_TICK_RATE_HZ, EntityId, Faction, NetEntityId, PlayerAppearance, UnitFaction,
};
use mmo_sim::horizontal_distance;

use crate::camera::OrbitCamera;
use crate::characters::CharacterVisual;
use crate::net::{ClientCombatFeed, LocalPlayerEntity};
use crate::targeting::CrosshairAimState;

const FLOATING_BAR_WIDTH: f32 = 58.0;
const FLOATING_BAR_HEIGHT: f32 = 7.0;
const FLOATING_BAR_WORLD_OFFSET_Y: f32 = 1.38;
const FLOATING_NUMBER_DURATION: f32 = 0.85;

#[derive(Component)]
struct FloatingHpBar {
    sim_entity: Entity,
    fill_entity: Entity,
}

#[derive(Component)]
struct FloatingCombatNumber {
    world_pos: Vec3,
    screen_jitter_x: f32,
    elapsed: f32,
    duration: f32,
    base_rgb: [f32; 3],
}

#[derive(Component)]
struct PlayerNameText;
#[derive(Component)]
struct PlayerHpFill;
#[derive(Component)]
struct PlayerHpText;
#[derive(Component)]
struct PlayerManaFill;
#[derive(Component)]
struct PlayerManaText;

#[derive(Component)]
struct HoverFrameRoot;
#[derive(Component)]
struct HoverNameText;
#[derive(Component)]
struct HoverHpFill;
#[derive(Component)]
struct HoverHpText;

#[derive(Component)]
struct ActionErrorText;

#[derive(Component)]
struct CastBarRoot;
#[derive(Component)]
struct CastBarFill;
#[derive(Component)]
struct CastBarText;

#[derive(Component)]
struct ActionSlotText(AbilityId);
#[derive(Component)]
struct ActionSlotBg(AbilityId);

#[derive(Component)]
struct CombatLogText;

/// Free-cursor action-combat UI: cursor-hovered unit inspector, Player Unit Frame, Cast Bar,
/// Action Bar (`LMB/1`–`5`), Error Toast, and Combat Log.
pub struct CombatUiPlugin;

impl Plugin for CombatUiPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_combat_ui).add_systems(
            Update,
            (
                update_hover_frame,
                update_player_frame,
                update_cast_bar_and_error,
                update_action_bar,
                update_combat_log,
                sync_floating_hp_bars,
                spawn_floating_damage_numbers,
                animate_floating_damage_numbers,
            ),
        );
    }
}

fn spawn_combat_ui(mut commands: Commands) {
    // 1. Top-Center: Cursor-Hovered Unit Readout + Error Banner
    commands
        .spawn((
            Name::new("TopCenterCombatContainer"),
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(14.0),
                left: Val::Percent(50.0),
                margin: UiRect::left(Val::Px(-145.0)),
                width: Val::Px(290.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                ..default()
            },
        ))
        .with_children(|top| {
            // Hovered Unit Frame (pure cursor inspection — no tab-target lock)
            top.spawn((
                HoverFrameRoot,
                Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::all(Val::Px(8.0)),
                    row_gap: Val::Px(4.0),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.06, 0.07, 0.10, 0.84)),
                Visibility::Hidden,
            ))
            .with_children(|frame| {
                frame.spawn((
                    HoverNameText,
                    Text::new("Unit"),
                    TextFont {
                        font_size: FontSize::Px(15.0),
                        ..default()
                    },
                    TextColor(Color::srgb(0.98, 0.86, 0.55)),
                ));
                frame
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(18.0),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.16, 0.10, 0.10)),
                    ))
                    .with_children(|bar| {
                        bar.spawn((
                            HoverHpFill,
                            Node {
                                width: Val::Percent(100.0),
                                height: Val::Percent(100.0),
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.84, 0.22, 0.20)),
                        ));
                    });
                frame.spawn((
                    HoverHpText,
                    Text::new("100 / 100"),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        ..default()
                    },
                    TextColor(Color::srgb(0.92, 0.94, 0.98)),
                ));
            });

            // Action Error Toast
            top.spawn((
                ActionErrorText,
                Text::new(""),
                TextFont {
                    font_size: FontSize::Px(15.0),
                    ..default()
                },
                TextColor(Color::srgb(1.0, 0.28, 0.24)),
            ));
        });

    // 2. Player Unit Frame (bottom-left)
    commands
        .spawn((
            Name::new("PlayerUnitFrame"),
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(16.0),
                left: Val::Px(16.0),
                width: Val::Px(240.0),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(Val::Px(10.0)),
                row_gap: Val::Px(5.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.06, 0.07, 0.10, 0.86)),
        ))
        .with_children(|frame| {
            frame.spawn((
                PlayerNameText,
                Text::new("Player"),
                TextFont {
                    font_size: FontSize::Px(15.0),
                    ..default()
                },
                TextColor(Color::srgb(0.95, 0.97, 1.0)),
            ));
            frame
                .spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(18.0),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.10, 0.18, 0.12)),
                ))
                .with_children(|bar| {
                    bar.spawn((
                        PlayerHpFill,
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.20, 0.74, 0.34)),
                    ));
                });
            frame.spawn((
                PlayerHpText,
                Text::new("HP 120 / 120"),
                TextFont {
                    font_size: FontSize::Px(12.0),
                    ..default()
                },
                TextColor(Color::srgb(0.85, 0.96, 0.88)),
            ));
            frame
                .spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(14.0),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.08, 0.12, 0.22)),
                ))
                .with_children(|bar| {
                    bar.spawn((
                        PlayerManaFill,
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.22, 0.48, 0.94)),
                    ));
                });
            frame.spawn((
                PlayerManaText,
                Text::new("MP 100 / 100"),
                TextFont {
                    font_size: FontSize::Px(12.0),
                    ..default()
                },
                TextColor(Color::srgb(0.80, 0.90, 1.0)),
            ));
        });

    // 3. Bottom-Center Cast Bar + Action Bar (LMB/1..5)
    commands
        .spawn((
            Name::new("BottomCenterActionArea"),
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(16.0),
                left: Val::Percent(50.0),
                margin: UiRect::left(Val::Px(-295.0)),
                width: Val::Px(590.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                ..default()
            },
        ))
        .with_children(|center| {
            center
                .spawn((
                    CastBarRoot,
                    Node {
                        width: Val::Px(300.0),
                        flex_direction: FlexDirection::Column,
                        padding: UiRect::all(Val::Px(4.0)),
                        row_gap: Val::Px(3.0),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.08, 0.06, 0.04, 0.88)),
                    Visibility::Hidden,
                ))
                .with_children(|cast| {
                    cast.spawn((
                        CastBarText,
                        Text::new("Casting..."),
                        TextFont {
                            font_size: FontSize::Px(13.0),
                            ..default()
                        },
                        TextColor(Color::srgb(1.0, 0.92, 0.65)),
                    ));
                    cast.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(12.0),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.18, 0.14, 0.08)),
                    ))
                    .with_children(|bar| {
                        bar.spawn((
                            CastBarFill,
                            Node {
                                width: Val::Percent(0.0),
                                height: Val::Percent(100.0),
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.95, 0.74, 0.18)),
                        ));
                    });
                });

            center
                .spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(8.0),
                    ..default()
                })
                .with_children(|bar| {
                    for ability in AbilityId::ALL {
                        let spec = ability.spec();
                        bar.spawn((
                            ActionSlotBg(ability),
                            Node {
                                width: Val::Px(110.0),
                                height: Val::Px(64.0),
                                padding: UiRect::all(Val::Px(6.0)),
                                flex_direction: FlexDirection::Column,
                                justify_content: JustifyContent::SpaceBetween,
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.08, 0.10, 0.15, 0.88)),
                        ))
                        .with_children(|slot| {
                            slot.spawn((
                                ActionSlotText(ability),
                                Text::new(format!("[{}] {}", spec.hotkey, spec.name)),
                                TextFont {
                                    font_size: FontSize::Px(12.0),
                                    ..default()
                                },
                                TextColor(Color::srgb(0.92, 0.95, 1.0)),
                            ));
                        });
                    }
                });
        });

    // 4. Compact Combat Log (bottom-right)
    commands
        .spawn((
            Name::new("CombatLogPanel"),
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(16.0),
                right: Val::Px(16.0),
                width: Val::Px(300.0),
                padding: UiRect::all(Val::Px(8.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.06, 0.09, 0.74)),
        ))
        .with_children(|panel| {
            panel.spawn((
                CombatLogText,
                Text::new("Combat Log:\n  Point cursor & press LMB / 1-5."),
                TextFont {
                    font_size: FontSize::Px(12.0),
                    ..default()
                },
                TextColor(Color::srgb(0.86, 0.90, 0.95)),
            ));
        });
}

type UnitInfoItem<'a> = (
    &'a NetEntityId,
    &'a CharacterState,
    Option<&'a PlayerAppearance>,
    Option<&'a UnitFaction>,
    Option<&'a CombatVitals>,
);

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_hover_frame(
    local_player: Res<LocalPlayerEntity>,
    aim_state: Res<CrosshairAimState>,
    units: Query<UnitInfoItem<'_>>,
    mut hover_root: Query<&mut Visibility, With<HoverFrameRoot>>,
    mut hover_name: Query<&mut Text, With<HoverNameText>>,
    mut hover_hp_fill: Query<(&mut Node, &mut BackgroundColor), With<HoverHpFill>>,
    mut hover_hp_text: Query<&mut Text, (With<HoverHpText>, Without<HoverNameText>)>,
) {
    let local_pos = local_player
        .0
        .and_then(|e| units.get(e).ok())
        .map(|(_, st, _, _, _)| st.position)
        .unwrap_or(Vec3::ZERO);

    let hovered = aim_state
        .hovered_unit
        .and_then(|hid| units.iter().find(|(net_id, _, _, _, _)| net_id.0 == hid));

    let Ok(mut root_vis) = hover_root.single_mut() else {
        return;
    };
    let Some((_, t_state, t_ap, t_faction, t_vitals)) = hovered else {
        *root_vis = Visibility::Hidden;
        return;
    };

    *root_vis = Visibility::Visible;
    let t_name = t_ap.map_or("Unit", |a| a.display_name.as_str());
    let dist = horizontal_distance(local_pos, t_state.position);
    let faction_tag = match t_faction.map(|f| f.0) {
        Some(Faction::HostileNpc) => "Hostile",
        Some(Faction::TrainingDummy) => "Dummy",
        _ => "Friendly",
    };

    if let Ok(mut text) = hover_name.single_mut() {
        text.0 = format!("{t_name} ({faction_tag}) — {dist:.1}m");
    }
    if let Some(vitals) = t_vitals {
        if let Ok((mut fill_node, mut fill_bg)) = hover_hp_fill.single_mut() {
            fill_node.width = Val::Percent(vitals.hp_fraction() * 100.0);
            fill_bg.0 = match t_faction.map(|f| f.0) {
                Some(Faction::HostileNpc) => Color::srgb(0.84, 0.22, 0.20),
                Some(Faction::TrainingDummy) => Color::srgb(0.86, 0.68, 0.20),
                _ => Color::srgb(0.22, 0.78, 0.36),
            };
        }
        if let Ok(mut text) = hover_hp_text.single_mut() {
            text.0 = if vitals.alive {
                format!("HP {} / {}", vitals.hp, vitals.max_hp)
            } else {
                "DEAD".to_string()
            };
        }
    }
}

#[allow(clippy::type_complexity)]
fn update_player_frame(
    local_player: Res<LocalPlayerEntity>,
    players: Query<(Option<&PlayerAppearance>, Option<&CombatVitals>)>,
    mut player_name: Query<&mut Text, With<PlayerNameText>>,
    mut player_hp_fill: Query<&mut Node, With<PlayerHpFill>>,
    mut player_hp_text: Query<&mut Text, (With<PlayerHpText>, Without<PlayerNameText>)>,
    mut player_mana_fill: Query<&mut Node, (With<PlayerManaFill>, Without<PlayerHpFill>)>,
    mut player_mana_text: Query<
        &mut Text,
        (
            With<PlayerManaText>,
            Without<PlayerNameText>,
            Without<PlayerHpText>,
        ),
    >,
) {
    let Some(local_entity) = local_player.0 else {
        return;
    };
    let Ok((local_ap, Some(vitals))) = players.get(local_entity) else {
        return;
    };

    let name = local_ap.map_or("Player", |a| a.display_name.as_str());
    let status = if !vitals.alive {
        " [DEAD - Respawning...]"
    } else if vitals.in_combat {
        " [COMBAT]"
    } else {
        ""
    };
    if let Ok(mut text) = player_name.single_mut() {
        text.0 = format!("{name}{status}");
    }
    if let Ok(mut node) = player_hp_fill.single_mut() {
        node.width = Val::Percent(vitals.hp_fraction() * 100.0);
    }
    if let Ok(mut text) = player_hp_text.single_mut() {
        text.0 = format!("HP {} / {}", vitals.hp, vitals.max_hp);
    }
    if let Ok(mut node) = player_mana_fill.single_mut() {
        node.width = Val::Percent(vitals.mana_fraction() * 100.0);
    }
    if let Ok(mut text) = player_mana_text.single_mut() {
        text.0 = format!("MP {} / {}", vitals.mana, vitals.max_mana);
    }
}

#[allow(clippy::type_complexity)]
fn update_cast_bar_and_error(
    local_player: Res<LocalPlayerEntity>,
    feed: Res<ClientCombatFeed>,
    casts: Query<&CastState>,
    mut cast_root: Query<&mut Visibility, With<CastBarRoot>>,
    mut cast_fill: Query<&mut Node, With<CastBarFill>>,
    mut cast_text: Query<&mut Text, With<CastBarText>>,
    mut error_text: Query<&mut Text, (With<ActionErrorText>, Without<CastBarText>)>,
) {
    if let Ok(mut err_txt) = error_text.single_mut() {
        err_txt.0 = feed
            .last_error
            .map(|(reason, _)| reason.message().to_string())
            .unwrap_or_default();
    }

    let Ok(mut root_vis) = cast_root.single_mut() else {
        return;
    };

    let active_cast = local_player
        .0
        .and_then(|e| casts.get(e).ok())
        .and_then(|c| c.0);

    let Some(active) = active_cast else {
        *root_vis = Visibility::Hidden;
        return;
    };

    *root_vis = Visibility::Visible;
    if let Ok(mut fill) = cast_fill.single_mut() {
        fill.width = Val::Percent(active.progress() * 100.0);
    }
    if let Ok(mut text) = cast_text.single_mut() {
        text.0 = format!(
            "{} — {:.1}s",
            active.ability.spec().name,
            active.remaining_secs()
        );
    }
}

fn update_action_bar(
    local_player: Res<LocalPlayerEntity>,
    player_query: Query<(&CombatVitals, &CombatCooldowns)>,
    mut slot_texts: Query<(&ActionSlotText, &mut Text)>,
    mut slot_bgs: Query<(&ActionSlotBg, &mut BackgroundColor)>,
) {
    let state = local_player.0.and_then(|e| player_query.get(e).ok());

    for (slot, mut text) in &mut slot_texts {
        let spec = slot.0.spec();
        let (rem_ticks, enough_mana) = state
            .map(|(v, cd)| (cd.effective_remaining_for(slot.0), v.mana >= spec.mana_cost))
            .unwrap_or((0, true));

        let status_line = if rem_ticks > 0 {
            let secs = f32::from(rem_ticks) / f32::from(DEFAULT_TICK_RATE_HZ);
            format!("CD {secs:.1}s")
        } else if !enough_mana {
            format!("Need {} MP", spec.mana_cost)
        } else if spec.cast_ticks > 0 {
            let cast_s = f32::from(spec.cast_ticks) / f32::from(DEFAULT_TICK_RATE_HZ);
            format!("{cast_s:.1}s | {} MP", spec.mana_cost)
        } else if spec.mana_cost > 0 {
            format!("Instant | {} MP", spec.mana_cost)
        } else {
            "Instant | Free".to_string()
        };

        text.0 = format!("[{}] {}\n{status_line}", spec.hotkey, spec.name);
    }

    for (slot, mut bg) in &mut slot_bgs {
        let spec = slot.0.spec();
        let (rem_ticks, enough_mana, alive) = state
            .map(|(v, cd)| {
                (
                    cd.effective_remaining_for(slot.0),
                    v.mana >= spec.mana_cost,
                    v.alive,
                )
            })
            .unwrap_or((0, true, true));

        bg.0 = if !alive {
            Color::srgba(0.14, 0.08, 0.08, 0.85)
        } else if rem_ticks > 0 {
            Color::srgba(0.06, 0.07, 0.10, 0.72)
        } else if !enough_mana {
            Color::srgba(0.08, 0.10, 0.24, 0.82)
        } else {
            Color::srgba(0.12, 0.16, 0.24, 0.92)
        };
    }
}

fn update_combat_log(
    local_player: Res<LocalPlayerEntity>,
    feed: Res<ClientCombatFeed>,
    units: Query<(&NetEntityId, Option<&PlayerAppearance>)>,
    mut log_text: Query<&mut Text, With<CombatLogText>>,
) {
    let Ok(mut text) = log_text.single_mut() else {
        return;
    };

    if feed.history.is_empty() {
        return;
    }

    let local_id = local_player
        .0
        .and_then(|e| units.get(e).ok())
        .map(|(id, _)| id.0);

    let names: HashMap<EntityId, &str> = units
        .iter()
        .map(|(id, ap)| (id.0, ap.map_or("Unit", |a| a.display_name.as_str())))
        .collect();

    let label = |id: EntityId| -> &str {
        if Some(id) == local_id {
            "You"
        } else {
            names.get(&id).copied().unwrap_or("Unit")
        }
    };

    let mut lines: Vec<String> = Vec::with_capacity(6);
    lines.push("Combat Log:".to_string());
    let start = feed.history.len().saturating_sub(5);
    for ev in feed.history.iter().skip(start) {
        let line = match ev.kind {
            CombatEventKind::AbilityHit {
                caster,
                target,
                ability,
                amount,
                is_heal,
            } => {
                if is_heal {
                    format!(
                        "  {} heal {} ({}) +{amount}",
                        label(caster),
                        label(target),
                        ability.spec().name
                    )
                } else {
                    format!(
                        "  {} hit {} ({}) -{amount}",
                        label(caster),
                        label(target),
                        ability.spec().name
                    )
                }
            }
            CombatEventKind::NpcMeleeHit {
                attacker,
                target,
                amount,
            } => format!("  {} strike {} -{amount}", label(attacker), label(target)),
            CombatEventKind::CastInterrupted { caster, ability } => {
                format!("  {}'s {} cancelled.", label(caster), ability.spec().name)
            }
            CombatEventKind::UnitDied { unit, .. } => format!("  {} died!", label(unit)),
            CombatEventKind::UnitRespawned { unit } => format!("  {} respawned.", label(unit)),
            CombatEventKind::MeleeCleave { .. }
            | CombatEventKind::GroundAoeBurst { .. }
            | CombatEventKind::ProjectileImpact { .. } => continue,
        };
        lines.push(line);
    }

    text.0 = lines.join("\n");
}

/// Projects compact world-space HP bars above every alive NPC and remote player.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_floating_hp_bars(
    mut commands: Commands,
    local_player: Res<LocalPlayerEntity>,
    cameras: Query<(&Camera, &GlobalTransform), With<OrbitCamera>>,
    visuals: Query<(&CharacterVisual, &Transform)>,
    units: Query<(Option<&UnitFaction>, &CombatVitals)>,
    mut bars: Query<(Entity, &FloatingHpBar, &mut Node, &mut Visibility)>,
    mut fill_nodes: Query<(&mut Node, &mut BackgroundColor), Without<FloatingHpBar>>,
) {
    let Ok((camera, cam_tf)) = cameras.single() else {
        return;
    };

    let mut pos_by_sim: HashMap<Entity, Vec3> = HashMap::new();
    for (visual, tf) in &visuals {
        if Some(visual.sim_entity) != local_player.0 {
            pos_by_sim.insert(visual.sim_entity, tf.translation);
        }
    }

    let mut existing_bars: HashMap<Entity, Entity> = HashMap::new();
    for (bar_entity, bar, mut node, mut vis) in &mut bars {
        let Some(&world_pos) = pos_by_sim.get(&bar.sim_entity) else {
            commands.entity(bar_entity).despawn();
            continue;
        };
        let Ok((faction, vitals)) = units.get(bar.sim_entity) else {
            commands.entity(bar_entity).despawn();
            continue;
        };
        existing_bars.insert(bar.sim_entity, bar_entity);

        if !vitals.alive {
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

    // Spawn floating HP bars for newly visible units.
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
fn spawn_floating_damage_numbers(
    mut commands: Commands,
    local_player: Res<LocalPlayerEntity>,
    feed: Res<ClientCombatFeed>,
    units: Query<&NetEntityId>,
    visuals: Query<(&CharacterVisual, &Transform)>,
) {
    if feed.frame_events.is_empty() {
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

    for (idx, ev) in feed.frame_events.iter().enumerate() {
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

        // Deterministic slight horizontal stagger so multi-hits stay readable.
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

fn animate_floating_damage_numbers(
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
