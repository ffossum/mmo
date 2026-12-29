use std::fs;

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use mmo_protocol::{CHARACTER_HALF_HEIGHT, InputCommand, SKIN_WIDTH, Tick, TransportId};
use mmo_sim::{
    ActiveTransports, CharacterState, DEFAULT_WORLD_SEED, MmoSimPlugin, NetEntityId, PendingInput,
    SIM_TICK_RATE_HZ, SimTick, SpatialQuery, TerrainManifest, TransportGeometryManifest,
    TransportPathManifest, WorldTerrainConfig, ZoneManifest, evaluate_transport_pose,
    evaluate_transport_pose_at_tick, load_glb_collision_mesh, resolve_asset_path,
    resolve_assets_dir, transport_cycle_duration_secs, world_solid_filter,
};

fn build_sim_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoSimPlugin {
            world_seed: DEFAULT_WORLD_SEED,
        },
    ));
    let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
    app.finish();
    app.cleanup();
    app.update();
    app.update();
    app
}

fn spawn_character(app: &mut App, state: CharacterState) -> Entity {
    app.world_mut()
        .spawn((
            NetEntityId(mmo_protocol::EntityId(1)),
            state,
            PendingInput::default(),
            Transform::from_translation(state.position),
        ))
        .id()
}

fn step_ticks(app: &mut App, entity: Entity, input: InputCommand, ticks: usize) {
    for _ in 0..ticks {
        app.world_mut()
            .entity_mut(entity)
            .insert(PendingInput(input));
        app.update();
    }
}

#[test]
fn all_committed_zone_manifests_parse_validate_and_reference_existing_assets() {
    let zones_dir = resolve_assets_dir().join("zones");
    assert!(
        zones_dir.is_dir(),
        "expected zones directory at {}",
        zones_dir.display()
    );

    let mut manifest_count = 0usize;
    for entry in fs::read_dir(&zones_dir).expect("read assets/zones") {
        let entry = entry.expect("dir entry");
        let manifest_path = entry.path().join("zone.ron");
        if !manifest_path.is_file() {
            continue;
        }
        manifest_count += 1;
        let manifest = ZoneManifest::load_path(&manifest_path).unwrap_or_else(|err| {
            panic!(
                "zone manifest '{}' failed to load/validate: {err}",
                manifest_path.display()
            )
        });

        // Verify all referenced static prop collision meshes exist and load cleanly.
        for prop in &manifest.static_props {
            let col_path = resolve_asset_path(&prop.collision_asset);
            let mesh = load_glb_collision_mesh(&col_path).unwrap_or_else(|err| {
                panic!(
                    "static prop '{}' collision mesh '{}' failed: {err}",
                    prop.name, prop.collision_asset
                )
            });
            assert!(mesh.triangle_count() > 0);
        }

        // Verify any MeshAsset transport collision meshes exist and load cleanly.
        for transport in &manifest.transports {
            if let TransportGeometryManifest::MeshAsset {
                collision_asset, ..
            } = &transport.geometry
            {
                let col_path = resolve_asset_path(collision_asset);
                let mesh = load_glb_collision_mesh(&col_path).unwrap_or_else(|err| {
                    panic!(
                        "transport '{}' collision mesh '{}' failed: {err}",
                        transport.name, collision_asset
                    )
                });
                assert!(mesh.triangle_count() > 0);
            }
        }

        // For procedural zones, verify aerial/ship transport routes clear terrain everywhere.
        if let TerrainManifest::ProceduralPoC { .. } = manifest.terrain {
            let terrain = manifest.to_terrain_config(None);
            for transport in &manifest.transports {
                if let TransportPathManifest::WaypointLoop { .. } = transport.path {
                    let cycle_ticks = (transport_cycle_duration_secs(&transport.path)
                        * f64::from(SIM_TICK_RATE_HZ))
                    .ceil() as u64;
                    for tick in (0..=cycle_ticks).step_by(5) {
                        let pose = evaluate_transport_pose_at_tick(transport, tick);
                        let ground = terrain.sample_height(pose.translation.x, pose.translation.z);
                        assert!(
                            pose.translation.y > ground + 0.3,
                            "ship '{}' at tick {tick} pos {:?} dipped too close to terrain height {ground}",
                            transport.name,
                            pose.translation
                        );
                    }
                }
            }
        }
    }

    assert!(
        manifest_count >= 1,
        "expected at least one committed zone.ron manifest under assets/zones/"
    );
}

#[test]
fn deterministic_elevator_and_ship_evaluation_is_periodic_and_large_tick_stable() {
    let manifest = ZoneManifest::load_default_zone().expect("load zone_01");
    let lift = manifest
        .transport_by_id(TransportId::new(1))
        .expect("Plaza Lift present");
    let ship = manifest
        .transport_by_id(TransportId::new(2))
        .expect("Stormwind Ferry present");

    // Elevator starts docked at bottom with zero velocity.
    let lift_t0 = evaluate_transport_pose_at_tick(lift, 0);
    assert_eq!(lift_t0.linear_velocity, Vec3::ZERO);
    assert!((lift_t0.translation.y - 0.0).abs() < 1e-4);

    // Mid-ascent (dwell_bottom=3.5s + 2.0s = 5.5s = tick 165) -> half height, positive upward velocity.
    let lift_mid = evaluate_transport_pose_at_tick(lift, 165);
    assert!(
        (lift_mid.translation.y - 3.0).abs() < 0.05,
        "expected lift halfway up (~3.0m), got {}",
        lift_mid.translation.y
    );
    assert!(lift_mid.linear_velocity.y > 1.0);

    // Docked at top (dwell_bottom=3.5s + travel=4.0s + 1.0s = 8.5s = tick 255).
    let lift_top = evaluate_transport_pose_at_tick(lift, 255);
    assert!((lift_top.translation.y - 6.0).abs() < 1e-4);
    assert_eq!(lift_top.linear_velocity, Vec3::ZERO);

    // Exact full-cycle periodicity even at huge tick offsets (simulating months of server uptime).
    let lift_cycle_ticks =
        (transport_cycle_duration_secs(&lift.path) * f64::from(SIM_TICK_RATE_HZ)).round() as u64;
    let ship_cycle_ticks =
        (transport_cycle_duration_secs(&ship.path) * f64::from(SIM_TICK_RATE_HZ)).round() as u64;
    assert_eq!(lift_cycle_ticks, 450); // 15s * 30Hz
    assert_eq!(ship_cycle_ticks, 960); // 32s * 30Hz

    let ship_t0 = evaluate_transport_pose_at_tick(ship, 0);
    let ship_huge = evaluate_transport_pose_at_tick(ship, ship_cycle_ticks * 100_000);
    assert!(
        ship_t0.translation.distance(ship_huge.translation) < 1e-4,
        "f64 modular cycle time must stay accurate at huge ticks: {:?} vs {:?}",
        ship_t0.translation,
        ship_huge.translation
    );

    // Fractional sub-tick evaluation lies smoothly between consecutive integer ticks.
    let p_a = evaluate_transport_pose(ship, 220.0, f64::from(SIM_TICK_RATE_HZ));
    let p_mid = evaluate_transport_pose(ship, 220.5, f64::from(SIM_TICK_RATE_HZ));
    let p_b = evaluate_transport_pose(ship, 221.0, f64::from(SIM_TICK_RATE_HZ));
    let chord_mid = p_a.translation.lerp(p_b.translation, 0.5);
    assert!(
        p_mid.translation.distance(chord_mid) < 0.02,
        "fractional pose should lie smoothly between adjacent ticks"
    );
}

#[test]
fn idle_character_is_carried_smoothly_by_elevator_and_rotating_ship() {
    let mut app = build_sim_app();
    let lift_id = TransportId::new(1);
    let ship_id = TransportId::new(2);

    // 1. Place character on Plaza Lift while docked at bottom (top surface at y = 0.15m).
    let lift_pose = app
        .world()
        .resource::<ActiveTransports>()
        .curr_pose(lift_id)
        .unwrap();
    let rider_lift = spawn_character(
        &mut app,
        CharacterState::standing_at(
            lift_pose.translation.x,
            lift_pose.translation.y + 0.15,
            lift_pose.translation.z,
            0.0,
        ),
    );
    // Walk 1 tiny tick to attach `standing_on`, then stand completely idle as lift rises to top!
    step_ticks(
        &mut app,
        rider_lift,
        InputCommand {
            move_forward: 0.1,
            ..Default::default()
        },
        1,
    );
    let attached_lift = *app.world().get::<CharacterState>(rider_lift).unwrap();
    assert_eq!(attached_lift.standing_on, Some(lift_id));
    let initial_local_lift = attached_lift.transport_local_pos;

    // Advance 250 ticks (~8.3s): lift finishes bottom dwell and reaches top (+6.0m).
    step_ticks(&mut app, rider_lift, InputCommand::default(), 250);
    let top_state = *app.world().get::<CharacterState>(rider_lift).unwrap();
    assert_eq!(top_state.standing_on, Some(lift_id));
    assert!(
        top_state.position.y > 6.0 + CHARACTER_HALF_HEIGHT,
        "rider should have been lifted to overlook height (~7.07m), got y={}",
        top_state.position.y
    );
    assert!(
        top_state.transport_local_pos.distance(initial_local_lift) < 0.03,
        "idle rider must not drift in lift-local space: start={initial_local_lift:?}, end={:?}",
        top_state.transport_local_pos
    );

    // 2. Now test a fresh app riding the rotating, climbing Stormwind Ferry across its voyage!
    let mut ship_app = build_sim_app();
    let ship_pose_0 = ship_app
        .world()
        .resource::<ActiveTransports>()
        .curr_pose(ship_id)
        .unwrap();
    // Stand off-center on the ship deck (`local = (1.2, 0.0, -1.5)`) to test yaw-rotation carry!
    let start_world = ship_pose_0.transform_point(Vec3::new(1.2, 0.0, -1.5));
    let rider_ship = spawn_character(
        &mut ship_app,
        CharacterState::standing_at(start_world.x, start_world.y, start_world.z, 0.0),
    );
    step_ticks(
        &mut ship_app,
        rider_ship,
        InputCommand {
            move_forward: 0.1,
            ..Default::default()
        },
        1,
    );
    let attached_ship = *ship_app.world().get::<CharacterState>(rider_ship).unwrap();
    assert_eq!(attached_ship.standing_on, Some(ship_id));
    let initial_local_ship = attached_ship.transport_local_pos;

    // Advance 360 ticks (12s): ship departs dock (6s dwell), climbs to y=6.8m, moves +21m east & rotates 70 deg!
    step_ticks(&mut ship_app, rider_ship, InputCommand::default(), 360);
    let cruising_state = *ship_app.world().get::<CharacterState>(rider_ship).unwrap();
    assert_eq!(
        cruising_state.standing_on,
        Some(ship_id),
        "idle rider must stay attached to rotating cruising ship"
    );
    assert!(
        cruising_state.position.x > 12.0 && cruising_state.position.y > 5.0,
        "rider should have cruised high and east with the ship, got {:?}",
        cruising_state.position
    );
    assert!(
        cruising_state
            .transport_local_pos
            .distance(initial_local_ship)
            < 0.04,
        "off-center rider must stay locked in ship-local coords through yaw rotation: start={initial_local_ship:?}, end={:?}",
        cruising_state.transport_local_pos
    );
}

#[test]
fn boarding_and_disembarking_ship_and_elevator_transition_cleanly() {
    let mut app = build_sim_app();
    let ship_id = TransportId::new(2);

    // Spawn on static SouthBoardingPier (center (-1.0, 0.15, 13.5), top y = 0.30m, south edge z = 16.0).
    let ent = spawn_character(
        &mut app,
        CharacterState::standing_at(-1.0, 0.30, 14.8, std::f32::consts::PI),
    );
    // Run south (+Z, yaw=PI faces +Z) onto the docked Stormwind Ferry (bow at z = 16.05m, top y = 0.30m).
    step_ticks(
        &mut app,
        ent,
        InputCommand {
            move_forward: 1.0,
            yaw: std::f32::consts::PI,
            ..Default::default()
        },
        15,
    );
    let boarded = *app.world().get::<CharacterState>(ent).unwrap();
    assert!(boarded.grounded);
    assert_eq!(
        boarded.standing_on,
        Some(ship_id),
        "walking south off SouthBoardingPier onto docked ship should board it (pos={:?})",
        boarded.position
    );

    // Turn north (yaw = 0 faces -Z) and walk back off the ship onto SouthBoardingPier!
    step_ticks(
        &mut app,
        ent,
        InputCommand {
            move_forward: 1.0,
            yaw: 0.0,
            ..Default::default()
        },
        18,
    );
    let disembarked = *app.world().get::<CharacterState>(ent).unwrap();
    assert!(disembarked.grounded);
    assert_eq!(
        disembarked.standing_on, None,
        "walking north back onto SouthBoardingPier should disembark cleanly (pos={:?})",
        disembarked.position
    );
    assert!(
        disembarked.position.z < 15.8,
        "character should be back on the pier, got z={}",
        disembarked.position.z
    );

    // Also verify riding Plaza Lift to the top and stepping west onto SouthwestOverlookDeck!
    let mut lift_app = build_sim_app();
    let lift_id = TransportId::new(1);
    // Jump directly to tick 240 (lift docked at top, y = 6.0 -> top surface = 6.15m).
    lift_app.world_mut().resource_mut::<SimTick>().0 = Tick::new(240);
    lift_app.update();
    let rider = spawn_character(
        &mut lift_app,
        CharacterState::standing_at(-4.5, 6.15, 8.5, std::f32::consts::FRAC_PI_2),
    );
    step_ticks(
        &mut lift_app,
        rider,
        InputCommand {
            move_forward: 0.1,
            yaw: std::f32::consts::FRAC_PI_2,
            ..Default::default()
        },
        1,
    );
    assert_eq!(
        lift_app
            .world()
            .get::<CharacterState>(rider)
            .unwrap()
            .standing_on,
        Some(lift_id)
    );
    // Walk west (-X, yaw = FRAC_PI_2) off the lift onto SouthwestOverlookDeck (x: -10.5..-6.3, top y = 6.15m).
    step_ticks(
        &mut lift_app,
        rider,
        InputCommand {
            move_forward: 1.0,
            yaw: std::f32::consts::FRAC_PI_2,
            ..Default::default()
        },
        16,
    );
    let on_overlook = *lift_app.world().get::<CharacterState>(rider).unwrap();
    assert!(on_overlook.grounded);
    assert_eq!(
        on_overlook.standing_on, None,
        "walking west off Plaza Lift onto SouthwestOverlookDeck should detach from transport"
    );
    assert!(
        on_overlook.position.x < -6.5
            && (on_overlook.position.y - (6.15 + CHARACTER_HALF_HEIGHT)).abs() < 0.12,
        "character should stand cleanly on Overlook Deck (y ~ 7.05), got {:?}",
        on_overlook.position
    );
}

#[test]
fn jumping_on_cruising_ship_lands_back_on_deck_and_jumping_off_falls_to_terrain() {
    let mut app = build_sim_app();
    let ship_id = TransportId::new(2);

    // Jump to tick 240 (8.0s): ship is actively cruising east & climbing at high speed!
    app.world_mut().resource_mut::<SimTick>().0 = Tick::new(240);
    app.update();
    let pose = app
        .world()
        .resource::<ActiveTransports>()
        .curr_pose(ship_id)
        .unwrap();
    assert!(
        pose.linear_velocity.length() > 2.0,
        "ship should be moving fast at tick 240, vel={:?}",
        pose.linear_velocity
    );

    let deck_center = pose.transform_point(Vec3::new(0.0, 0.0, -1.0));
    let rider = spawn_character(
        &mut app,
        CharacterState::standing_at(deck_center.x, deck_center.y, deck_center.z, 0.0),
    );
    // Attach to ship deck first.
    step_ticks(
        &mut app,
        rider,
        InputCommand {
            move_forward: 0.05,
            ..Default::default()
        },
        1,
    );
    assert_eq!(
        app.world()
            .get::<CharacterState>(rider)
            .unwrap()
            .standing_on,
        Some(ship_id)
    );

    // Jump straight up with neutral WASD! Velocity inheritance must carry rider with the ship.
    step_ticks(
        &mut app,
        rider,
        InputCommand {
            jump: true,
            ..Default::default()
        },
        1,
    );
    let airborne = *app.world().get::<CharacterState>(rider).unwrap();
    assert!(
        !airborne.grounded,
        "character should be airborne after jump"
    );
    assert_eq!(airborne.standing_on, None);

    // Let jump arc complete (~35 ticks) -> must land cleanly BACK on the moving ship deck!
    step_ticks(&mut app, rider, InputCommand::default(), 35);
    let relanded = *app.world().get::<CharacterState>(rider).unwrap();
    assert!(
        relanded.grounded && relanded.standing_on == Some(ship_id),
        "jumping straight up on a cruising ship must land back on deck, got state={relanded:?}"
    );

    // Now run & jump forward off the open bow (-Z in ship local space) to disembark mid-air!
    let ship_yaw = app
        .world()
        .resource::<ActiveTransports>()
        .curr_pose(ship_id)
        .unwrap()
        .yaw;
    step_ticks(
        &mut app,
        rider,
        InputCommand {
            move_forward: 1.0,
            yaw: ship_yaw,
            ..Default::default()
        },
        18,
    );
    step_ticks(
        &mut app,
        rider,
        InputCommand {
            move_forward: 1.0,
            yaw: ship_yaw,
            jump: true,
            ..Default::default()
        },
        1,
    );
    step_ticks(&mut app, rider, InputCommand::default(), 65);
    let on_ground = *app.world().get::<CharacterState>(rider).unwrap();
    assert!(
        on_ground.grounded,
        "player should land safely on terrain below"
    );
    assert_eq!(
        on_ground.standing_on, None,
        "jumping off the bow should land on terrain, not remain on ship"
    );
    let terrain = WorldTerrainConfig::default();
    let ground_y = terrain.sample_height(on_ground.position.x, on_ground.position.z);
    assert!(
        (on_ground.position.y - (ground_y + CHARACTER_HALF_HEIGHT)).abs() < 0.25,
        "landed height {} should match terrain height {} + half_height",
        on_ground.position.y,
        ground_y
    );
}

#[test]
fn multi_deck_ship_supports_under_canopy_roof_detection_and_walking_up_stairs_to_upper_deck() {
    let mut app = build_sim_app();
    let ship_id = TransportId::new(2);

    // Ship is docked at tick 0..180 with yaw = 0 at (-1.0, 0.30, 19.75).
    let pose = app
        .world()
        .resource::<ActiveTransports>()
        .curr_pose(ship_id)
        .unwrap();

    // 1. Stand underneath `ShipUpperHelmDeck` (local offset (-0.8, 2.45, 2.15), underside y = 2.30m).
    let under_world = pose.transform_point(Vec3::new(-0.8, 0.0, 2.0));
    let ent = spawn_character(
        &mut app,
        CharacterState::standing_at(under_world.x, under_world.y, under_world.z, 0.0),
    );
    step_ticks(
        &mut app,
        ent,
        InputCommand {
            move_forward: 0.05,
            ..Default::default()
        },
        1,
    );
    let under_state = *app.world().get::<CharacterState>(ent).unwrap();
    assert_eq!(under_state.standing_on, Some(ship_id));
    assert!(
        (under_state.transport_local_pos.y - (CHARACTER_HALF_HEIGHT + SKIN_WIDTH)).abs() < 0.08,
        "should be standing on lower deck, got local={:?}",
        under_state.transport_local_pos
    );

    // Verify upward raycast detects the upper helm deck roof right overhead (drives DeckRoof cutaway!).
    let roof_hit = {
        let mut sys = IntoSystem::into_system(move |spatial_query: SpatialQuery| -> Option<f32> {
            let head = under_state.position + Vec3::Y * 0.9;
            let filter = world_solid_filter();
            spatial_query
                .cast_ray(head, Dir3::Y, 8.0, true, &filter)
                .map(|hit| head.y + hit.distance)
        });
        sys.initialize(app.world_mut());
        sys.run((), app.world_mut()).unwrap()
    };
    assert!(
        roof_hit.is_some(),
        "standing under ShipUpperHelmDeck must detect overhead deck ceiling for cutaway"
    );

    // 2. Walk up the starboard staircase (`local x = 2.15, z = -1.2 -> +2.4`) and then west onto Upper Helm Deck!
    let foot_of_stairs = pose.transform_point(Vec3::new(2.15, 0.0, -1.0));
    let climber = spawn_character(
        &mut app,
        CharacterState::standing_at(
            foot_of_stairs.x,
            foot_of_stairs.y,
            foot_of_stairs.z,
            std::f32::consts::PI,
        ),
    );
    // Climb south (+Z) up all 7 stairs.
    step_ticks(
        &mut app,
        climber,
        InputCommand {
            move_forward: 1.0,
            yaw: std::f32::consts::PI,
            ..Default::default()
        },
        20,
    );
    // Step west (-X) onto `ShipUpperHelmDeck` (top local y = 2.60m).
    step_ticks(
        &mut app,
        climber,
        InputCommand {
            move_forward: 1.0,
            yaw: std::f32::consts::FRAC_PI_2,
            ..Default::default()
        },
        14,
    );
    let upper_state = *app.world().get::<CharacterState>(climber).unwrap();
    assert!(upper_state.grounded);
    assert_eq!(upper_state.standing_on, Some(ship_id));
    assert!(
        upper_state.transport_local_pos.y > 2.5 + CHARACTER_HALF_HEIGHT,
        "climber should reach upper helm deck (local y ~ 3.52m), got local={:?}",
        upper_state.transport_local_pos
    );
}
