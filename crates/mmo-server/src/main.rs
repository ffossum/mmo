use std::net::SocketAddr;

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use mmo_protocol::sim_tick_duration;
use mmo_server::{MmoServerConfig, MmoServerPlugin};

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut config = MmoServerConfig::default();
    if let Ok(addr_str) = std::env::var("MMO_BIND_ADDR")
        && let Ok(parsed) = addr_str.parse::<SocketAddr>()
    {
        config.bind_addr = parsed;
    }

    App::new()
        .add_plugins((
            MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(sim_tick_duration())),
            MmoServerPlugin { config },
        ))
        .run();
}
