pub mod combat;
pub mod mesh_collider;
pub mod movement;
pub mod terrain;
pub mod transport;
pub mod zone_manifest;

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
    STEP_HEIGHT, TransportId, character_collider, step_character, step_character_full,
    step_character_with_casting, world_solid_filter, world_static_filter,
};
pub use terrain::{
    DEFAULT_WORLD_SEED, SPAWN_RING_RADIUS, SPAWN_RING_SLOTS, StaticObstacle, StaticPropPlacement,
    WorldGeometrySource, WorldObstacle, WorldTerrain, WorldTerrainConfig, spawn_world_geometry,
};
pub use transport::{
    ActiveTransportEntry, ActiveTransports, TransportCollider, TransportPose,
    build_transport_collider, evaluate_transport_pose, evaluate_transport_pose_at_tick,
    spawn_zone_transports, transport_cycle_duration_secs, update_transport_colliders,
};
pub use zone_manifest::{
    DEFAULT_ZONE_MANIFEST_ASSET, NpcSpawnManifest, StaticObstacleManifest, StaticPropManifest,
    TelegraphManifest, TerrainManifest, TransportBoxPart, TransportGeometryManifest,
    TransportManifest, TransportPathManifest, TransportWaypoint, ZoneLightManifest, ZoneManifest,
    ZoneManifestError,
};

/// Ordered pre-step stages in `FixedPreUpdate` so synchronized ticks and kinematic transport
/// colliders refresh before `avian3d`'s `PhysicsSchedule` updates `ColliderTree`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimPreSet {
    /// Sync `SimTick` from external network timeline (e.g. `lightyear::LocalTimeline`).
    SyncTick,
    /// Move kinematic transport colliders to their deterministic poses for `SimTick`.
    UpdateTransports,
}

/// Ordered simulation stages in `FixedUpdate` shared by `mmo-server`, `mmo-client`, and `lightyear`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimSet {
    /// Populate `PendingInput` before character movement runs.
    Input,
    /// Execute `step_character_full` for entities carrying `PendingInput` and sync `Transform`.
    Step,
    /// Post-movement hooks (tick counter advancement, AOI updates, telemetry, visual sync).
    PostStep,
}

/// Monotonically increasing simulation tick counter (synced from `lightyear`'s `LocalTimeline` in
/// networked apps, or incremented locally in standalone `mmo-sim` unit tests).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SimTick(pub Tick);

/// Marker resource inserted by `mmo-server` and `mmo-client` when `SimTick` is driven externally
/// by `lightyear`'s synchronized `LocalTimeline` (disables standalone `advance_sim_tick`).
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct SimTickDrivenExternally;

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
        // Load default ZoneManifest unless the caller already inserted a custom one (e.g. multi-zone or tests).
        let manifest = app
            .world()
            .get_resource::<ZoneManifest>()
            .cloned()
            .unwrap_or_else(|| {
                ZoneManifest::load_default_zone().expect("default zone manifest must load")
            });
        let terrain_config = manifest.to_terrain_config(Some(self.world_seed));

        // Register only the minimal avian3d spatial-query plugin subset (ADR-012).
        // Scheduled in `FixedPreUpdate` immediately after `SimPreSet::UpdateTransports` so
        // `SpatialQuery` in `FixedUpdate` (`SimSet::Step`) always sees exact tick-`T` kinematic
        // transport colliders during both live ticks and `lightyear` rollback replays (ADR-021).
        app.add_plugins((
            PhysicsSchedulePlugin::new(FixedPreUpdate),
            ColliderHierarchyPlugin,
            ColliderTransformPlugin::new(FixedPreUpdate),
            ColliderBackendPlugin::<Collider>::new(FixedPreUpdate),
            ColliderTreePlugin::<Collider>::default(),
            SpatialQueryPlugin::new(FixedPreUpdate),
            PhysicsTransformPlugin::new(FixedPreUpdate),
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
        .insert_resource(manifest)
        .insert_resource(terrain_config)
        .insert_resource(SimTick::default())
        .init_resource::<ActiveTransports>()
        .configure_sets(
            FixedPreUpdate,
            (
                SimPreSet::SyncTick,
                SimPreSet::UpdateTransports,
                PhysicsSystems::First,
            )
                .chain(),
        )
        .configure_sets(
            FixedUpdate,
            (SimSet::Input, SimSet::Step, SimSet::PostStep).chain(),
        )
        .add_systems(Startup, spawn_world_geometry)
        .add_systems(
            FixedPreUpdate,
            update_transport_colliders.in_set(SimPreSet::UpdateTransports),
        )
        .add_systems(FixedUpdate, step_characters_system.in_set(SimSet::Step))
        .add_systems(
            FixedUpdate,
            advance_sim_tick
                .in_set(SimSet::PostStep)
                .run_if(not(resource_exists::<SimTickDrivenExternally>)),
        );
    }
}

type StepCharacterItem<'a> = (
    &'a mut CharacterState,
    &'a PendingInput,
    &'a mut Transform,
    Option<&'a CastState>,
);

fn step_characters_system(
    spatial_query: SpatialQuery,
    transports: Res<ActiveTransports>,
    mut query: Query<StepCharacterItem<'_>>,
) {
    let filter = world_solid_filter();
    for (mut state, pending_input, mut transform, cast_state) in &mut query {
        let is_casting = cast_state.is_some_and(|c| c.0.is_some());
        let next = step_character_full(
            *state,
            pending_input.0,
            SIM_DT,
            is_casting,
            &spatial_query,
            &filter,
            &transports,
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
