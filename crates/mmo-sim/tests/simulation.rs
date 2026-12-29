use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use mmo_protocol::{AbilityId, ActiveCast, AimData, CastState, EntityId, InputCommand};
use mmo_sim::{
    BACKPEDAL_MULTIPLIER, CAST_MOVE_SPEED_MULTIPLIER, CHARACTER_HALF_HEIGHT, CharacterState,
    DEFAULT_WORLD_SEED, MmoSimPlugin, NetEntityId, PendingInput, RUN_SPEED, SPAWN_RING_SLOTS,
    SimSet, SimTick, WorldTerrainConfig,
};

fn build_headless_sim_app(seed: u64) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoSimPlugin { world_seed: seed },
    ));
    let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
    // Run startup + two updates so Bevy TimePlugin and avian3d SpatialQuery index initialize cleanly.
    app.finish();
    app.cleanup();
    app.update();
    app.update();
    app
}

fn spawn_test_character(app: &mut App, state: CharacterState) -> Entity {
    app.world_mut()
        .spawn((
            NetEntityId(EntityId(1)),
            state,
            PendingInput::default(),
            Transform::from_translation(state.position),
        ))
        .id()
}

fn step_fixed_ticks(app: &mut App, entity: Entity, inputs: &[InputCommand]) {
    for &cmd in inputs {
        let before = app.world().resource::<SimTick>().0;
        app.world_mut().entity_mut(entity).insert(PendingInput(cmd));
        app.update();
        let after = app.world().resource::<SimTick>().0;
        assert_eq!(
            after.raw(),
            before.raw() + 1,
            "each manual update should advance exactly 1 fixed tick"
        );
    }
}

#[test]
fn idle_grounded_character_sleeps_and_rotates_yaw() {
    let mut app = build_headless_sim_app(DEFAULT_WORLD_SEED);
    let start = CharacterState::standing_at(0.0, 0.0, 0.0, 0.0);
    let entity = spawn_test_character(&mut app, start);

    let state_tick_on_spawn = app
        .world()
        .entity(entity)
        .get_ref::<CharacterState>()
        .unwrap()
        .last_changed();
    let transform_tick_on_spawn = app
        .world()
        .entity(entity)
        .get_ref::<Transform>()
        .unwrap()
        .last_changed();

    // Multiple idle ticks on a grounded character must leave CharacterState and Transform
    // change ticks untouched so lightyear/replicon emit zero replication updates.
    step_fixed_ticks(&mut app, entity, &[InputCommand::default(); 5]);
    assert_eq!(
        app.world()
            .entity(entity)
            .get_ref::<CharacterState>()
            .unwrap()
            .last_changed(),
        state_tick_on_spawn,
        "idle grounded character must not trigger Changed<CharacterState> when state is unchanged"
    );
    assert_eq!(
        app.world()
            .entity(entity)
            .get_ref::<Transform>()
            .unwrap()
            .last_changed(),
        transform_tick_on_spawn,
        "idle grounded character must not trigger Changed<Transform> when state is unchanged"
    );

    step_fixed_ticks(
        &mut app,
        entity,
        &[InputCommand {
            yaw: 1.25,
            ..Default::default()
        }],
    );

    assert_ne!(
        app.world()
            .entity(entity)
            .get_ref::<CharacterState>()
            .unwrap()
            .last_changed(),
        state_tick_on_spawn,
        "rotating yaw must trigger Changed<CharacterState>"
    );
    let after = *app.world().get::<CharacterState>(entity).unwrap();
    assert_eq!(after.position, start.position);
    assert_eq!(after.velocity, Vec3::ZERO);
    assert!(after.grounded);
    assert!((after.yaw - 1.25).abs() < 1e-6);
}

#[test]
fn character_falls_and_lands_on_terrain_heightfield() {
    let mut app = build_headless_sim_app(DEFAULT_WORLD_SEED);
    let config = WorldTerrainConfig::new(DEFAULT_WORLD_SEED);

    // Spawn at (24.0, height + 4.0, 20.0) over rolling hills, airborne.
    let x = 24.0;
    let z = 20.0;
    let expected_ground = config.sample_height(x, z);
    let start = CharacterState {
        position: Vec3::new(x, expected_ground + CHARACTER_HALF_HEIGHT + 4.0, z),
        velocity: Vec3::ZERO,
        yaw: 0.0,
        grounded: false,
        ..Default::default()
    };
    let entity = spawn_test_character(&mut app, start);

    let idle = vec![InputCommand::default(); 60];
    step_fixed_ticks(&mut app, entity, &idle);

    let final_state = *app.world().get::<CharacterState>(entity).unwrap();
    assert!(final_state.grounded, "character should land on terrain");
    let expected_center_y = expected_ground + CHARACTER_HALF_HEIGHT;
    assert!(
        (final_state.position.y - expected_center_y).abs() < 0.15,
        "expected center y near {expected_center_y}, got {}",
        final_state.position.y
    );
}

#[test]
fn character_stops_at_blocking_wall_and_steps_up_low_ledge() {
    let mut app = build_headless_sim_app(DEFAULT_WORLD_SEED);

    // 1. Run east (+X) toward the wall centered at x = 9.0 (face at x = 8.0).
    let start_east = CharacterState::standing_at(5.0, 0.0, 0.0, -std::f32::consts::FRAC_PI_2);
    let ent_wall = spawn_test_character(&mut app, start_east);
    let run_east = vec![
        InputCommand {
            move_forward: 1.0,
            move_right: 0.0,
            yaw: -std::f32::consts::FRAC_PI_2,
            jump: false,
        };
        60
    ];
    step_fixed_ticks(&mut app, ent_wall, &run_east);

    let wall_state = *app.world().get::<CharacterState>(ent_wall).unwrap();
    assert!(
        wall_state.position.x < 7.7,
        "character should be blocked before wall face at x=8.0, got x={}",
        wall_state.position.x
    );
    assert!(
        wall_state.position.x > 7.0,
        "character should advance up to wall face, got x={}",
        wall_state.position.x
    );

    // 2. Run west (-X) onto the low 0.30m step centered at x = -6.0 (x = -7.5..-4.5).
    // 12 ticks at 7.0 m/s = 2.8m travel -> lands cleanly on top of the ledge around x = -5.8.
    let start_west = CharacterState::standing_at(-3.0, 0.0, 0.0, std::f32::consts::FRAC_PI_2);
    let ent_step = spawn_test_character(&mut app, start_west);
    let run_west = vec![
        InputCommand {
            move_forward: 1.0,
            move_right: 0.0,
            yaw: std::f32::consts::FRAC_PI_2,
            jump: false,
        };
        12
    ];
    step_fixed_ticks(&mut app, ent_step, &run_west);

    let step_state = *app.world().get::<CharacterState>(ent_step).unwrap();
    assert!(
        step_state.position.x < -5.0 && step_state.position.x > -7.5,
        "character should be standing on the low step (-7.5..-4.5), got x={}",
        step_state.position.x
    );
    assert!(
        step_state.position.y > CHARACTER_HALF_HEIGHT + 0.20,
        "character should have stepped up onto 0.30m ledge, got y={}",
        step_state.position.y
    );
}

#[test]
fn character_jumps_and_lands_cleanly() {
    let mut app = build_headless_sim_app(DEFAULT_WORLD_SEED);
    let start = CharacterState::standing_at(0.0, 0.0, 0.0, 0.0);
    let entity = spawn_test_character(&mut app, start);

    // Tick 1: press jump.
    step_fixed_ticks(
        &mut app,
        entity,
        &[InputCommand {
            jump: true,
            ..Default::default()
        }],
    );

    let after_jump = *app.world().get::<CharacterState>(entity).unwrap();
    assert!(
        !after_jump.grounded,
        "character should be airborne after jump"
    );
    assert!(after_jump.position.y > start.position.y + 0.1);

    let mut max_y = after_jump.position.y;
    for _ in 2..=40u64 {
        step_fixed_ticks(&mut app, entity, &[InputCommand::default()]);
        let st = *app.world().get::<CharacterState>(entity).unwrap();
        max_y = max_y.max(st.position.y);
    }

    assert!(
        max_y > start.position.y + 1.0,
        "jump apex should exceed +1.0m, got delta={}",
        max_y - start.position.y
    );
    let landed = *app.world().get::<CharacterState>(entity).unwrap();
    assert!(landed.grounded, "character should land back on plaza");
    assert!((landed.position.y - start.position.y).abs() < 0.08);
}

#[test]
fn character_climbs_walkable_terrain_slopes() {
    let mut app = build_headless_sim_app(DEFAULT_WORLD_SEED);
    let config = WorldTerrainConfig::new(DEFAULT_WORLD_SEED);

    // Start at the edge of the flat plaza and run out across the rolling hills (+Z / -X).
    let start_x = -12.0;
    let start_z = 12.0;
    let start_ground = config.sample_height(start_x, start_z);
    let start = CharacterState::standing_at(start_x, start_ground, start_z, std::f32::consts::PI);
    let entity = spawn_test_character(&mut app, start);

    // Run for 3 seconds (90 ticks = ~21m) across hilly terrain.
    let run_hills = vec![
        InputCommand {
            move_forward: 1.0,
            move_right: 0.0,
            yaw: std::f32::consts::PI,
            jump: false,
        };
        90
    ];
    step_fixed_ticks(&mut app, entity, &run_hills);

    let final_state = *app.world().get::<CharacterState>(entity).unwrap();
    assert!(
        final_state.grounded,
        "character should remain grounded on walkable slopes"
    );
    assert!(
        final_state.position.z > start_z + 18.0,
        "character should traverse rolling hills smoothly, got z={}",
        final_state.position.z
    );
    let expected_ground = config.sample_height(final_state.position.x, final_state.position.z);
    let expected_y = expected_ground + CHARACTER_HALF_HEIGHT;
    assert!(
        (final_state.position.y - expected_y).abs() < 0.25,
        "character y ({}) should track terrain heightfield ({expected_y})",
        final_state.position.y
    );
}

#[test]
fn sim_set_ordering_executes_input_before_step_and_post_step() {
    #[derive(Resource, Default)]
    struct ObservedZ(Vec<f32>);

    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoSimPlugin {
            world_seed: DEFAULT_WORLD_SEED,
        },
    ))
    .init_resource::<ObservedZ>()
    .add_systems(
        FixedUpdate,
        (|mut q: Query<&mut PendingInput>| {
            for mut input in &mut q {
                input.0 = InputCommand {
                    move_forward: 1.0,
                    ..Default::default()
                };
            }
        })
        .in_set(SimSet::Input),
    )
    .add_systems(
        FixedUpdate,
        (|q: Query<&CharacterState>, mut observed: ResMut<ObservedZ>| {
            for st in &q {
                observed.0.push(st.position.z);
            }
        })
        .in_set(SimSet::PostStep),
    );

    let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
    app.finish();
    app.cleanup();
    app.update();
    app.update();

    let start = CharacterState::standing_at(0.0, 0.0, 0.0, 0.0);
    spawn_test_character(&mut app, start);

    // Single fixed tick: Input sets move_forward=1.0 -> Step moves along -Z -> PostStep observes it.
    app.update();

    let observed = &app.world().resource::<ObservedZ>().0;
    assert_eq!(observed.len(), 1);
    assert!(
        observed[0] < -0.1,
        "SimSet::PostStep should observe movement produced by SimSet::Input on the same tick, got z={}",
        observed[0]
    );
}

#[test]
fn all_spawn_ring_slots_are_free_of_obstacles_and_can_move() {
    let mut app = build_headless_sim_app(DEFAULT_WORLD_SEED);
    let config = WorldTerrainConfig::new(DEFAULT_WORLD_SEED);

    for slot in 0..SPAWN_RING_SLOTS {
        let spawn = config.spawn_point_for_slot(slot);
        let start = CharacterState::standing_at(spawn.x, spawn.y, spawn.z, 0.0);
        let entity = spawn_test_character(&mut app, start);

        // Move forward for 6 ticks (~1.4m) — should advance freely with zero obstruction.
        let run = vec![
            InputCommand {
                move_forward: 1.0,
                ..Default::default()
            };
            6
        ];
        step_fixed_ticks(&mut app, entity, &run);

        let after = *app.world().get::<CharacterState>(entity).unwrap();
        assert!(
            after.grounded,
            "spawn slot {slot} at {spawn:?} should remain grounded"
        );
        assert!(
            after.position.z < start.position.z - 1.0,
            "spawn slot {slot} at {spawn:?} appears obstructed (start={:?}, after={:?})",
            start.position,
            after.position
        );
        app.world_mut().despawn(entity);
    }
}

#[test]
fn casting_slows_movement_to_backpedal_speed_in_all_directions() {
    let mut app = build_headless_sim_app(DEFAULT_WORLD_SEED);
    let expected_speed = RUN_SPEED * CAST_MOVE_SPEED_MULTIPLIER;
    assert_eq!(CAST_MOVE_SPEED_MULTIPLIER, BACKPEDAL_MULTIPLIER);

    for (label, move_forward, move_right) in [
        ("forward", 1.0, 0.0),
        ("backward", -1.0, 0.0),
        ("strafe", 0.0, 1.0),
    ] {
        let start = CharacterState::standing_at(0.0, 0.0, 0.0, 0.0);
        let entity = spawn_test_character(&mut app, start);
        app.world_mut()
            .entity_mut(entity)
            .insert(CastState(Some(ActiveCast {
                ability: AbilityId::Fireball,
                aim: AimData::default(),
                elapsed_ticks: 0,
                total_ticks: 60,
            })));

        let move_inputs = vec![
            InputCommand {
                move_forward,
                move_right,
                yaw: 0.0,
                jump: false,
            };
            10
        ];
        step_fixed_ticks(&mut app, entity, &move_inputs);

        let after = *app.world().get::<CharacterState>(entity).unwrap();
        let horiz_speed = Vec2::new(after.velocity.x, after.velocity.z).length();
        assert!(
            (horiz_speed - expected_speed).abs() < 0.05,
            "casting {label} movement speed should be ~{expected_speed:.2} m/s, got {horiz_speed:.2}"
        );
        app.world_mut().despawn(entity);
    }
}

#[test]
fn omni_directional_movement_runs_at_full_speed_while_facing_cursor() {
    let mut app = build_headless_sim_app(DEFAULT_WORLD_SEED);

    for (label, move_forward, move_right) in [
        ("forward", 1.0, 0.0),
        ("backward", -1.0, 0.0),
        ("strafe", 0.0, 1.0),
    ] {
        let start = CharacterState::standing_at(0.0, 0.0, 0.0, 0.0);
        let entity = spawn_test_character(&mut app, start);
        let move_inputs = vec![
            InputCommand {
                move_forward,
                move_right,
                yaw: 0.0,
                jump: false,
            };
            8
        ];
        step_fixed_ticks(&mut app, entity, &move_inputs);
        let after = *app.world().get::<CharacterState>(entity).unwrap();
        let horiz_speed = Vec2::new(after.velocity.x, after.velocity.z).length();
        assert!(
            (horiz_speed - RUN_SPEED).abs() < 0.05,
            "non-casting {label} movement speed should be full {RUN_SPEED:.2} m/s, got {horiz_speed:.2}"
        );
        app.world_mut().despawn(entity);
    }
}
