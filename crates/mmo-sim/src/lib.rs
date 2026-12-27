pub mod combat;
pub mod mesh_collider;
pub mod movement;
pub mod terrain;

use avian3d::collider_tree::ColliderTreeSystems;
use avian3d::prelude::*;
use bevy::prelude::*;
use mmo_protocol::{CastState, Tick, sim_tick_duration};

pub use avian3d::prelude::{SpatialQuery, SpatialQueryFilter};
pub use combat::{
    CrosshairHit, LINE_OF_SIGHT_EYE_OFFSET_Y, PROJECTILE_MUZZLE_FORWARD,
    PROJECTILE_MUZZLE_OFFSET_Y, ProjectileStepOutcome, UnitHitbox, clamp_ground_aim_point,
    forward_from_yaw, has_line_of_sight, horizontal_distance, is_facing_target,
    raycast_crosshair_aim, resolve_ground_aoe_hits, resolve_melee_cleave_hits,
    resolve_telegraph_hits, step_projectile_segment, validate_ability_start,
    validate_cast_completion, yaw_toward,
};
pub use mesh_collider::{
    MeshColliderError, StaticCollisionMesh, WorldStaticMesh, load_glb_collision_mesh,
    parse_glb_collision_mesh, resolve_asset_path, resolve_assets_dir, spawn_trimesh_collider,
    spawn_trimesh_collider_at,
};

pub use movement::{
    BACKPEDAL_MULTIPLIER, CAST_MOVE_SPEED_MULTIPLIER, CHARACTER_CYLINDER_LENGTH,
    CHARACTER_HALF_HEIGHT, CHARACTER_RADIUS, CharacterState, GRAVITY, GameLayer, JUMP_VELOCITY,
    MAX_SLOPE_ANGLE_RAD, NetEntityId, PendingInput, RUN_SPEED, SIM_DT, SIM_TICK_RATE_HZ,
    STEP_HEIGHT, character_collider, step_character, step_character_with_casting,
    world_static_filter,
};
pub use terrain::{
    DEFAULT_WORLD_SEED, SPAWN_RING_RADIUS, SPAWN_RING_SLOTS, StaticObstacle, StaticPropPlacement,
    WorldGeometrySource, WorldObstacle, WorldTerrain, WorldTerrainConfig, spawn_world_geometry,
};

/// Ordered simulation stages in `FixedUpdate` shared by `mmo-server`, `mmo-client`, and `lightyear`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimSet {
    /// Populate `PendingInput` before character movement runs.
    Input,
    /// Execute `step_character` for entities carrying `PendingInput` and sync `Transform`.
    Step,
    /// Post-movement hooks (tick counter advancement, AOI updates, telemetry, visual sync).
    PostStep,
}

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
        // Register only the minimal avian3d spatial-query plugin subset.
        // Dynamic solver, joints, forces, narrowphase, broadphase pair generation, and
        // physics interpolation are intentionally omitted until dynamic bodies are needed.
        app.add_plugins((
            PhysicsSchedulePlugin::new(FixedPostUpdate),
            ColliderHierarchyPlugin,
            ColliderTransformPlugin::new(FixedPostUpdate),
            ColliderBackendPlugin::<Collider>::new(FixedPostUpdate),
            ColliderTreePlugin::<Collider>::default(),
            SpatialQueryPlugin::new(FixedPostUpdate),
            PhysicsTransformPlugin::new(FixedPostUpdate),
        ))
        // Without BroadPhaseCorePlugin/SolverSchedulePlugin, explicitly anchor the collider tree
        // maintenance sets into PhysicsStepSystems so PhysicsSchedule has unambiguous ordering.
        .configure_sets(
            PhysicsSchedule,
            (
                ColliderTreeSystems::UpdateAabbs,
                ColliderTreeSystems::BeginOptimize,
            )
                .chain()
                .in_set(PhysicsStepSystems::BroadPhase),
        )
        .configure_sets(
            PhysicsSchedule,
            ColliderTreeSystems::EndOptimize.in_set(PhysicsStepSystems::Solver),
        )
        .insert_resource(Time::<Fixed>::from_duration(sim_tick_duration()))
        .insert_resource(WorldTerrainConfig::new(self.world_seed))
        .insert_resource(SimTick::default())
        .configure_sets(
            FixedUpdate,
            (SimSet::Input, SimSet::Step, SimSet::PostStep).chain(),
        )
        .add_systems(Startup, spawn_world_geometry)
        .add_systems(FixedUpdate, step_characters_system.in_set(SimSet::Step))
        .add_systems(FixedUpdate, advance_sim_tick.in_set(SimSet::PostStep));
    }
}

type StepCharacterItem<'a> = (
    &'a mut CharacterState,
    &'a PendingInput,
    &'a mut Transform,
    Option<&'a CastState>,
);

fn step_characters_system(spatial_query: SpatialQuery, mut query: Query<StepCharacterItem<'_>>) {
    let filter = world_static_filter();
    for (mut state, pending_input, mut transform, cast_state) in &mut query {
        let is_casting = cast_state.is_some_and(|c| c.0.is_some());
        let next = step_character_with_casting(
            *state,
            pending_input.0,
            SIM_DT,
            is_casting,
            &spatial_query,
            &filter,
        );
        // Only trigger Bevy change detection (and therefore lightyear/replicon network updates)
        // when the character state actually changed.
        if state.set_if_neq(next) {
            transform.translation = next.position;
            transform.rotation = Quat::from_rotation_y(next.yaw);
        }
    }
}

fn advance_sim_tick(mut tick: ResMut<SimTick>) {
    tick.0 = tick.0.next();
}
