use bevy::prelude::*;
use mmo_protocol::PROTOCOL_VERSION;
use mmo_sim::MmoSimPlugin;

fn main() {
    App::new()
        .add_plugins((
            DefaultPlugins.set(WindowPlugin {
                primary_window: Some(Window {
                    title: format!("MMO Client (proto v{PROTOCOL_VERSION})"),
                    ..default()
                }),
                ..default()
            }),
            MmoSimPlugin::default(),
        ))
        .run();
}
