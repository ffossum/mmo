use std::net::SocketAddr;

use bevy::prelude::*;
use mmo_client::net::{ClientNetConfig, MmoClientNetPlugin};
use mmo_protocol::PROTOCOL_VERSION;

fn main() {
    let mut config = ClientNetConfig::default();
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

    App::new()
        .add_plugins((
            DefaultPlugins.set(WindowPlugin {
                primary_window: Some(Window {
                    title: format!("MMO Client (proto v{PROTOCOL_VERSION})"),
                    ..default()
                }),
                ..default()
            }),
            MmoClientNetPlugin { config },
        ))
        .run();
}
