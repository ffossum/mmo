use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use lightyear::prelude::{Connected, Disconnected, Interpolated, PingManager};
use mmo_protocol::{CharacterState, Faction, PlayerAppearance, UnitFaction};
use mmo_sim::ZoneManifest;

use crate::net::{ClientConnectionEntity, LocalPlayerEntity, ReceivedWelcome};

/// Refresh cadence for the top-right FPS readout so numbers stay legible without per-frame UI churn.
const FPS_REFRESH_SECS: f32 = 0.20;

/// Toggleable debug HUD state (`F3` toggles overlay, `F4` toggles logical ghost capsule).
#[derive(Resource, Debug)]
pub struct DebugHudState {
    pub visible: bool,
    pub show_ghost: bool,
}

impl Default for DebugHudState {
    fn default() -> Self {
        Self {
            visible: true,
            show_ghost: false,
        }
    }
}

#[derive(Component)]
struct DebugHudRoot;

#[derive(Component)]
struct DebugHudText;

#[derive(Component)]
struct FpsCounterText;

#[derive(Resource, Debug)]
struct FpsRefreshTimer(Timer);

impl Default for FpsRefreshTimer {
    fn default() -> Self {
        Self(Timer::from_seconds(FPS_REFRESH_SECS, TimerMode::Repeating))
    }
}

/// Renders an always-visible top-right FPS counter and a compact `F3`-toggleable telemetry &
/// controls overlay in the top-left corner.
pub struct DebugHudPlugin;

impl Plugin for DebugHudPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<FrameTimeDiagnosticsPlugin>() {
            app.add_plugins(FrameTimeDiagnosticsPlugin::default());
        }
        app.init_resource::<DebugHudState>()
            .init_resource::<FpsRefreshTimer>()
            .add_systems(Startup, (spawn_debug_hud, spawn_fps_counter))
            .add_systems(
                Update,
                (
                    (toggle_debug_hud, update_debug_hud_text).chain(),
                    update_fps_counter_text,
                ),
            );
    }
}

fn spawn_debug_hud(mut commands: Commands) {
    commands
        .spawn((
            Name::new("DebugHudRoot"),
            DebugHudRoot,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(12.0),
                left: Val::Px(12.0),
                padding: UiRect::all(Val::Px(10.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.07, 0.10, 0.72)),
        ))
        .with_children(|parent| {
            parent.spawn((
                DebugHudText,
                Text::new("Connecting..."),
                TextFont {
                    font_size: FontSize::Px(14.0),
                    ..default()
                },
                TextColor(Color::srgb(0.92, 0.96, 1.0)),
            ));
        });
}

fn spawn_fps_counter(mut commands: Commands) {
    commands
        .spawn((
            Name::new("FpsCounterRoot"),
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(12.0),
                right: Val::Px(12.0),
                padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.07, 0.10, 0.72)),
        ))
        .with_children(|parent| {
            parent.spawn((
                FpsCounterText,
                Text::new("-- FPS"),
                TextFont {
                    font_size: FontSize::Px(14.0),
                    ..default()
                },
                TextColor(Color::srgb(0.45, 0.95, 0.55)),
            ));
        });
}

fn update_fps_counter_text(
    time: Res<Time>,
    mut timer: ResMut<FpsRefreshTimer>,
    diagnostics: Res<DiagnosticsStore>,
    mut query: Query<(&mut Text, &mut TextColor), With<FpsCounterText>>,
) {
    if !timer.0.tick(time.delta()).just_finished() {
        return;
    }
    let Ok((mut text, mut color)) = query.single_mut() else {
        return;
    };

    let fps = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed());
    let frame_ms = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
        .and_then(|d| d.smoothed());

    if let Some(fps) = fps {
        let ms = frame_ms.unwrap_or(if fps > 0.0 { 1000.0 / fps } else { 0.0 });
        text.0 = format!("{fps:>3.0} FPS ({ms:.1} ms)");
        color.0 = if fps >= 55.0 {
            Color::srgb(0.45, 0.95, 0.55)
        } else if fps >= 30.0 {
            Color::srgb(0.98, 0.82, 0.32)
        } else {
            Color::srgb(0.98, 0.36, 0.32)
        };
    }
}

fn toggle_debug_hud(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<DebugHudState>,
    mut roots: Query<&mut Visibility, With<DebugHudRoot>>,
) {
    if keys.just_pressed(KeyCode::F3) {
        state.visible = !state.visible;
        for mut vis in &mut roots {
            *vis = if state.visible {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };
        }
    }
    if keys.just_pressed(KeyCode::F4) {
        state.show_ghost = !state.show_ghost;
    }
}

type ConnectionHudItem<'a> = (
    Has<Connected>,
    Option<&'a Disconnected>,
    Option<&'a PingManager>,
);

#[allow(clippy::too_many_arguments)]
fn update_debug_hud_text(
    hud_state: Res<DebugHudState>,
    manifest: Res<ZoneManifest>,
    welcome: Res<ReceivedWelcome>,
    local_player: Res<LocalPlayerEntity>,
    connection: Query<ConnectionHudItem<'_>, With<ClientConnectionEntity>>,
    local_states: Query<&CharacterState>,
    remotes: Query<(Option<&PlayerAppearance>, Option<&UnitFaction>), With<Interpolated>>,
    mut texts: Query<&mut Text, With<DebugHudText>>,
) {
    if !hud_state.visible {
        return;
    }
    let Ok(mut text) = texts.single_mut() else {
        return;
    };

    let (is_connected, disconnected, rtt_ms) = connection
        .single()
        .map(|(conn, disc, ping)| {
            (
                conn,
                disc.map(|d| d.reason.clone()),
                ping.map(|p| p.rtt().as_secs_f32() * 1000.0),
            )
        })
        .unwrap_or((false, None, None));

    let status_line = match (is_connected, disconnected, &welcome.0) {
        (true, _, Some(w)) => format!(
            "Status: CONNECTED | {} | {} ({}) | {} | {} | RTT: {:.1} ms",
            w.zone_id,
            w.character_id,
            w.ownership_epoch,
            w.session_id,
            w.player_entity_id,
            rtt_ms.unwrap_or(0.0)
        ),
        (true, _, None) => format!(
            "Status: CONNECTED (awaiting welcome) | RTT: {:.1} ms",
            rtt_ms.unwrap_or(0.0)
        ),
        (false, Some(reason), _) => {
            format!("Status: DISCONNECTED ({reason:?}) — press R to reconnect")
        }
        (false, None, _) => "Status: CONNECTING...".to_string(),
    };

    let pos_line = if let Some(ent) = local_player.0
        && let Ok(st) = local_states.get(ent)
    {
        let horiz_speed = Vec2::new(st.velocity.x, st.velocity.z).length();
        let transport_tag = match st.standing_on {
            Some(tid) => {
                let name = manifest
                    .transport_by_id(tid)
                    .map_or("Transport", |t| t.name.as_str());
                format!(" | On: {name} ({tid})")
            }
            None => String::new(),
        };
        format!(
            "Pos: ({:+.2}, {:+.2}, {:+.2}) | Speed: {:.1} m/s | Yaw: {:.2} | {}{transport_tag}",
            st.position.x,
            st.position.y,
            st.position.z,
            horiz_speed,
            st.yaw,
            if st.grounded { "Grounded" } else { "Airborne" }
        )
    } else {
        "Pos: waiting for player spawn...".to_string()
    };

    let mut remote_players: Vec<&str> = Vec::new();
    let mut npc_count = 0usize;
    for (ap, faction) in &remotes {
        if matches!(
            faction.map(|f| f.0),
            Some(Faction::HostileNpc | Faction::TrainingDummy)
        ) {
            npc_count += 1;
        } else {
            remote_players.push(ap.map_or("Remote", |a| a.display_name.as_str()));
        }
    }
    let remotes_line = if remote_players.is_empty() {
        format!("Remote Players: 0 | Zone NPCs: {npc_count}")
    } else {
        format!(
            "Remote Players: {} ({}) | Zone NPCs: {npc_count}",
            remote_players.len(),
            remote_players.join(", ")
        )
    };

    let ghost_flag = if hud_state.show_ghost { "ON" } else { "OFF" };

    text.0 = format!(
        "{status_line}\n{pos_line}\n{remotes_line}\nGhost (F4): {ghost_flag} | Toggle HUD: F3\nCamera: Hold RMB Orbit + Face Cam | Scroll Zoom | Move: WASD + Space (Cursor Face in Combat/Cast)\nSkills (Aim at Cursor, 200ms Buffer): LMB/1 Cleave | 2 Fireball | 3 Quick Bolt | 4 Heal Ring | 5 Arcane Blast | Esc Cancel"
    );
}
