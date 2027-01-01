use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use bevy::prelude::*;
use mmo_client::camera::OrbitCameraPlugin;
use mmo_client::characters::CharacterVisualsPlugin;
use mmo_client::combat_ui::CombatUiPlugin;
use mmo_client::combat_vfx::CombatVfxPlugin;
use mmo_client::hud::DebugHudPlugin;
use mmo_client::input::PlayerInputPlugin;
use mmo_client::net::{ClientNetConfig, MmoClientNetPlugin};
use mmo_client::occlusion::OcclusionCutoutPlugin;
use mmo_client::targeting::TargetingAndCombatInputPlugin;
use mmo_client::transports::TransportVisualsPlugin;
use mmo_client::world::WorldRenderPlugin;
use mmo_protocol::{PROTOCOL_VERSION, parse_netcode_key_hex};

fn load_client_private_key() -> [u8; 32] {
    if let Ok(hex) = std::env::var("MMO_NETCODE_KEY_HEX") {
        return parse_netcode_key_hex(&hex)
            .unwrap_or_else(|err| panic!("invalid MMO_NETCODE_KEY_HEX: {err}"));
    }

    #[cfg(feature = "dev-auth")]
    {
        mmo_protocol::dev_auth::DEV_PRIVATE_KEY
    }

    #[cfg(not(feature = "dev-auth"))]
    {
        panic!(
            "MMO_NETCODE_KEY_HEX (64 hex chars) is required when compiled without the `dev-auth` feature"
        );
    }
}

fn default_unique_client_id() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(1);
    let pid = u64::from(std::process::id());
    ((pid & 0xFFFF) << 16) | (nanos & 0xFFFF) | 1
}

fn parse_client_config() -> ClientNetConfig {
    let mut config = ClientNetConfig::with_private_key(load_client_private_key());
    config.client_id = default_unique_client_id();

    if let Ok(addr_str) = std::env::var("MMO_SERVER_ADDR")
        && let Ok(parsed) = addr_str.parse::<SocketAddr>()
    {
        config.server_addr = parsed;
    }
    if let Ok(id_str) = std::env::var("MMO_CLIENT_ID")
        && let Ok(id) = id_str.parse::<u64>()
    {
        config.client_id = id;
    }
    if let Ok(name) = std::env::var("MMO_DISPLAY_NAME")
        && !name.trim().is_empty()
    {
        config.display_name = name;
    }

    // Optional CLI overrides: --server <addr> --client-id <id> --name <name>
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--server" => {
                if let Some(val) = args.next()
                    && let Ok(parsed) = val.parse::<SocketAddr>()
                {
                    config.server_addr = parsed;
                }
            }
            "--client-id" => {
                if let Some(val) = args.next()
                    && let Ok(id) = val.parse::<u64>()
                {
                    config.client_id = id;
                }
            }
            "--name" => {
                if let Some(val) = args.next()
                    && !val.trim().is_empty()
                {
                    config.display_name = val;
                }
            }
            _ => {}
        }
    }

    if config.display_name == "Adventurer" {
        config.display_name = format!("Hero-{}", config.client_id % 1000);
    }

    config
}

fn main() {
    let config = parse_client_config();
    let window_title = format!(
        "MMO Client — {} (proto v{PROTOCOL_VERSION})",
        config.display_name
    );

    let assets_dir = mmo_sim::resolve_assets_dir().to_string_lossy().into_owned();

    App::new()
        .add_plugins((
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: window_title,
                        resolution: (1280, 720).into(),
                        ..default()
                    }),
                    ..default()
                })
                .set(AssetPlugin {
                    file_path: assets_dir,
                    ..default()
                }),
            MmoClientNetPlugin { config },
            WorldRenderPlugin,
            OcclusionCutoutPlugin,
            TransportVisualsPlugin,
            CharacterVisualsPlugin,
            OrbitCameraPlugin,
            PlayerInputPlugin,
            TargetingAndCombatInputPlugin,
            CombatVfxPlugin,
            CombatUiPlugin,
            DebugHudPlugin,
        ))
        .run();
}
