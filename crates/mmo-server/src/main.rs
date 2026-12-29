use std::net::SocketAddr;

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use mmo_protocol::parse_netcode_key_hex;
use mmo_server::{MmoServerConfig, MmoServerPlugin, SERVER_IO_POLL_INTERVAL};

fn load_server_private_key() -> [u8; 32] {
    if let Ok(hex) = std::env::var("MMO_NETCODE_KEY_HEX") {
        return parse_netcode_key_hex(&hex)
            .unwrap_or_else(|err| panic!("invalid MMO_NETCODE_KEY_HEX: {err}"));
    }

    #[cfg(feature = "dev-auth")]
    {
        tracing::warn!(
            "MMO_NETCODE_KEY_HEX not set; falling back to dev-auth DEV_PRIVATE_KEY (dev builds only)"
        );
        mmo_protocol::dev_auth::DEV_PRIVATE_KEY
    }

    #[cfg(not(feature = "dev-auth"))]
    {
        panic!(
            "MMO_NETCODE_KEY_HEX (64 hex chars) is required when compiled without the `dev-auth` feature"
        );
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut config = MmoServerConfig::with_private_key(load_server_private_key());
    if let Ok(addr_str) = std::env::var("MMO_BIND_ADDR")
        && let Ok(parsed) = addr_str.parse::<SocketAddr>()
    {
        config.bind_addr = parsed;
    }

    App::new()
        .add_plugins((
            MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(SERVER_IO_POLL_INTERVAL)),
            MmoServerPlugin { config },
        ))
        .run();
}
