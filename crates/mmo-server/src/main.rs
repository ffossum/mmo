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
    // Exclude `lightyear_debug` by default: lightyear emits per-packet client timing diagnostics
    // (including late/rewritten untrusted client inputs) at ERROR under `lightyear_debug::input`.
    // Untrusted client jitter or malicious packet delays must never flood production server logs
    // or stall the 30 Hz tick loop on log I/O. Override via `RUST_LOG` when profiling netcode.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,lightyear_debug=off")),
        )
        .init();

    let mut config = MmoServerConfig::with_private_key(load_server_private_key());
    if let Ok(addr_str) = std::env::var("MMO_BIND_ADDR")
        && let Ok(parsed) = addr_str.parse::<SocketAddr>()
    {
        config.bind_addr = parsed;
    }
    if let Ok(public_str) = std::env::var("MMO_PUBLIC_ADDRS") {
        for entry in public_str
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Ok(parsed) = entry.parse::<SocketAddr>()
                && !config.additional_expected_addresses.contains(&parsed)
            {
                config.additional_expected_addresses.push(parsed);
            }
        }
    }

    // Optional CLI overrides: --bind <addr> --public-addr <addr> (repeatable)
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                if let Some(val) = args.next()
                    && let Ok(parsed) = val.parse::<SocketAddr>()
                {
                    config.bind_addr = parsed;
                }
            }
            "--public-addr" => {
                if let Some(val) = args.next()
                    && let Ok(parsed) = val.parse::<SocketAddr>()
                    && !config.additional_expected_addresses.contains(&parsed)
                {
                    config.additional_expected_addresses.push(parsed);
                }
            }
            _ => {}
        }
    }

    App::new()
        .add_plugins((
            MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(SERVER_IO_POLL_INTERVAL)),
            MmoServerPlugin { config },
        ))
        .run();
}
