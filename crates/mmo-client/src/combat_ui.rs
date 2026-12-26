use std::collections::HashMap;

use bevy::prelude::*;
use mmo_protocol::{
    AbilityId, CastState, CharacterState, CombatCooldowns, CombatEventKind, CombatVitals,
    CurrentTarget, DEFAULT_TICK_RATE_HZ, EntityId, Faction, NetEntityId, PlayerAppearance,
    UnitFaction,
};
use mmo_sim::horizontal_distance;

use crate::net::{ClientCombatFeed, LocalPlayerEntity};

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
struct TargetFrameRoot;
#[derive(Component)]
struct TargetNameText;
#[derive(Component)]
struct TargetHpFill;
#[derive(Component)]
struct TargetHpText;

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
struct AutoAttackBadgeText;

#[derive(Component)]
struct CombatLogText;

/// Classic WoW–style combat UI: Player/Target Unit Frames, Cast Bar, Action Bar (`1`–`5`),
/// Action Error banner, and compact Combat Log.
pub struct CombatUiPlugin;

impl Plugin for CombatUiPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_combat_ui).add_systems(
            Update,
            (
                update_player_and_target_frames,
                update_cast_bar_and_error,
                update_action_bar,
                update_combat_log,
            ),
        );
    }
}

fn spawn_combat_ui(mut commands: Commands) {
    // 1. Target Unit Frame + Action Error banner (top-center)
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
            // Target Frame
            top.spawn((
                TargetFrameRoot,
                Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::all(Val::Px(8.0)),
                    row_gap: Val::Px(4.0),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.06, 0.07, 0.10, 0.86)),
                Visibility::Hidden,
            ))
            .with_children(|frame| {
                frame.spawn((
                    TargetNameText,
                    Text::new("Target"),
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
                            height: Val::Px(20.0),
                            ..default()
                        },
                        BackgroundColor(Color::srgb(0.16, 0.10, 0.10)),
                    ))
                    .with_children(|bar| {
                        bar.spawn((
                            TargetHpFill,
                            Node {
                                width: Val::Percent(100.0),
                                height: Val::Percent(100.0),
                                ..default()
                            },
                            BackgroundColor(Color::srgb(0.82, 0.22, 0.20)),
                        ));
                    });
                frame.spawn((
                    TargetHpText,
                    Text::new("100 / 100"),
                    TextFont {
                        font_size: FontSize::Px(13.0),
                        ..default()
                    },
                    TextColor(Color::srgb(0.92, 0.94, 0.98)),
                ));
            });

            // Action Error Toast (Classic WoW red error banner)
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
            // HP Bar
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
            // Mana Bar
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

    // 3. Bottom-Center Cast Bar + Action Bar (1..5)
    commands
        .spawn((
            Name::new("BottomCenterActionArea"),
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(16.0),
                left: Val::Percent(50.0),
                margin: UiRect::left(Val::Px(-285.0)),
                width: Val::Px(570.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                ..default()
            },
        ))
        .with_children(|center| {
            // Player Cast Bar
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

            // Auto-Attack status line
            center.spawn((
                AutoAttackBadgeText,
                Text::new("Auto-Attack (T): OFF"),
                TextFont {
                    font_size: FontSize::Px(12.0),
                    ..default()
                },
                TextColor(Color::srgb(0.76, 0.80, 0.86)),
            ));

            // 5-Slot Action Bar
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
                                width: Val::Px(106.0),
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
                Text::new("Combat Log:\n  Press Tab or click a target."),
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
    Option<&'a CurrentTarget>,
);

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn update_player_and_target_frames(
    local_player: Res<LocalPlayerEntity>,
    units: Query<UnitInfoItem<'_>>,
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
    mut target_root: Query<&mut Visibility, With<TargetFrameRoot>>,
    mut target_name: Query<
        &mut Text,
        (
            With<TargetNameText>,
            Without<PlayerNameText>,
            Without<PlayerHpText>,
            Without<PlayerManaText>,
        ),
    >,
    mut target_hp_fill: Query<
        (&mut Node, &mut BackgroundColor),
        (
            With<TargetHpFill>,
            Without<PlayerHpFill>,
            Without<PlayerManaFill>,
        ),
    >,
    mut target_hp_text: Query<
        &mut Text,
        (
            With<TargetHpText>,
            Without<PlayerNameText>,
            Without<PlayerHpText>,
            Without<PlayerManaText>,
            Without<TargetNameText>,
        ),
    >,
) {
    let Some(local_entity) = local_player.0 else {
        return;
    };
    let Ok((_, local_state, local_ap, _, local_vitals, local_target)) = units.get(local_entity)
    else {
        return;
    };

    if let Some(vitals) = local_vitals {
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

    let target_id = local_target.and_then(|t| t.0);
    let Ok(mut root_vis) = target_root.single_mut() else {
        return;
    };

    let Some(target_id) = target_id else {
        *root_vis = Visibility::Hidden;
        return;
    };

    let found = units
        .iter()
        .find(|(net_id, _, _, _, _, _)| net_id.0 == target_id);

    let Some((_, t_state, t_ap, t_faction, t_vitals, _)) = found else {
        *root_vis = Visibility::Hidden;
        return;
    };

    *root_vis = Visibility::Visible;
    let t_name = t_ap.map_or("Unit", |a| a.display_name.as_str());
    let dist = horizontal_distance(local_state.position, t_state.position);
    let faction_tag = match t_faction.map(|f| f.0) {
        Some(Faction::HostileNpc) => "Hostile",
        Some(Faction::TrainingDummy) => "Dummy",
        _ => "Friendly",
    };

    if let Ok(mut text) = target_name.single_mut() {
        text.0 = format!("{t_name} ({faction_tag}) — {dist:.1}m");
    }

    if let Some(vitals) = t_vitals {
        if let Ok((mut fill_node, mut fill_bg)) = target_hp_fill.single_mut() {
            fill_node.width = Val::Percent(vitals.hp_fraction() * 100.0);
            fill_bg.0 = match t_faction.map(|f| f.0) {
                Some(Faction::HostileNpc) => Color::srgb(0.84, 0.22, 0.20),
                Some(Faction::TrainingDummy) => Color::srgb(0.86, 0.68, 0.20),
                _ => Color::srgb(0.22, 0.78, 0.36),
            };
        }
        if let Ok(mut text) = target_hp_text.single_mut() {
            if vitals.alive {
                text.0 = format!("HP {} / {}", vitals.hp, vitals.max_hp);
            } else {
                text.0 = "DEAD".to_string();
            }
        }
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

#[allow(clippy::type_complexity)]
fn update_action_bar(
    local_player: Res<LocalPlayerEntity>,
    player_query: Query<(&CombatVitals, &CombatCooldowns)>,
    mut slot_texts: Query<(&ActionSlotText, &mut Text)>,
    mut slot_bgs: Query<(&ActionSlotBg, &mut BackgroundColor)>,
    mut auto_text: Query<
        (&mut Text, &mut TextColor),
        (With<AutoAttackBadgeText>, Without<ActionSlotText>),
    >,
) {
    let state = local_player.0.and_then(|e| player_query.get(e).ok());

    if let Ok((mut badge, mut color)) = auto_text.single_mut() {
        let on = state.is_some_and(|(_, cd)| cd.auto_attack_active);
        badge.0 = if on {
            "Auto-Attack (T): ACTIVE".to_string()
        } else {
            "Auto-Attack (T): OFF".to_string()
        };
        color.0 = if on {
            Color::srgb(1.0, 0.72, 0.22)
        } else {
            Color::srgb(0.72, 0.76, 0.82)
        };
    }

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
                } else if amount == 0 {
                    format!(
                        "  {} cast {} (no targets)",
                        label(caster),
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
            CombatEventKind::AutoAttackHit {
                attacker,
                target,
                amount,
            } => format!("  {} strike {} -{amount}", label(attacker), label(target)),
            CombatEventKind::CastInterrupted { caster, ability } => {
                format!("  {}'s {} interrupted!", label(caster), ability.spec().name)
            }
            CombatEventKind::UnitDied { unit, .. } => format!("  {} died!", label(unit)),
            CombatEventKind::UnitRespawned { unit } => format!("  {} respawned.", label(unit)),
        };
        lines.push(line);
    }

    text.0 = lines.join("\n");
}
