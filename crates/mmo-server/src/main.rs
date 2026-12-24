use std::time::Duration;

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use mmo_protocol::ZoneId;
use mmo_sim::{DEFAULT_WORLD_SEED, MmoSimPlugin, SIM_DT};

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let zone_id = ZoneId::new(1);
    tracing::info!(%zone_id, seed = DEFAULT_WORLD_SEED, "booting headless mmo-server");

    App::new()
        .add_plugins((
            MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f32(
                SIM_DT,
            ))),
            MmoSimPlugin::default(),
        ))
        .run();
}
