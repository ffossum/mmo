pub mod movement;
pub mod terrain;

use avian3d::prelude::*;
use bevy::prelude::*;
use mmo_protocol::Tick;

pub use movement::{
    BACKPEDAL_MULTIPLIER, CHARACTER_CYLINDER_LENGTH, CHARACTER_HALF_HEIGHT, CHARACTER_RADIUS,
    CharacterState, GRAVITY, GameLayer, JUMP_VELOCITY, MAX_SLOPE_ANGLE_RAD, NetEntityId,
    PendingInput, RUN_SPEED, SIM_DT, SIM_TICK_RATE_HZ, STEP_HEIGHT, character_collider,
    step_character, world_static_filter,
};
pub use terrain::{
    DEFAULT_WORLD_SEED, StaticObstacle, WorldObstacle, WorldTerrain, WorldTerrainConfig,
    spawn_world_geometry,
};

/// Monotonically increasing simulation tick counter incremented every `FixedUpdate`.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SimTick(pub Tick);

/// Shared headless simulation plugin used identically by `mmo-server` and `mmo-client`.
#[derive(Debug, Clone, Copy)]
pub struct MmoSimPlugin {
    pub world_seed: u64,
}

impl Default for MmoSimPlugin {
    fn default() -> Self {
        Self {
            world_seed: DEFAULT_WORLD_SEED,
        }
    }
}

impl Plugin for MmoSimPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(PhysicsPlugins::default())
            .insert_resource(Time::<Fixed>::from_hz(f64::from(SIM_TICK_RATE_HZ)))
            .insert_resource(WorldTerrainConfig::new(self.world_seed))
            .insert_resource(SimTick::default())
            .add_systems(Startup, spawn_world_geometry)
            .add_systems(
                FixedUpdate,
                (step_characters_system, advance_sim_tick).chain(),
            );
    }
}

fn step_characters_system(
    spatial_query: SpatialQuery,
    mut query: Query<(&mut CharacterState, &PendingInput, &mut Transform)>,
) {
    let filter = world_static_filter();
    for (mut state, pending_input, mut transform) in &mut query {
        let next = step_character(*state, pending_input.0, SIM_DT, &spatial_query, &filter);
        *state = next;
        transform.translation = next.position;
        transform.rotation = Quat::from_rotation_y(next.yaw);
    }
}

fn advance_sim_tick(mut tick: ResMut<SimTick>) {
    tick.0 = tick.0.next();
}
