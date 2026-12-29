use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use lightyear::prelude::client::input::InputSystems;
use lightyear::prelude::client::*;
use lightyear::prelude::input::native::{ActionState, InputMarker};
use lightyear::prelude::*;
use mmo_protocol::dev_auth::DEV_PRIVATE_KEY;
use mmo_protocol::{
    CharacterId, CharacterState, ClientHello, ControlChannel, EntityId, InputCommand,
    MmoProtocolPlugin, NetEntityId, PROTOCOL_ID, PROTOCOL_VERSION, PlayerAppearance, ServerWelcome,
    Tick, TransportId, sim_tick_duration,
};
use mmo_server::character_state::InMemoryCharacterRegistry;
use mmo_server::{MmoServerConfig, MmoServerPlugin, ServerBoundAddr};
use mmo_sim::{
    ActiveTransports, DEFAULT_WORLD_SEED, MmoSimPlugin, PendingInput, SimPreSet, SimSet, SimTick,
    SimTickDrivenExternally,
};

#[derive(Resource, Default)]
struct TestDesiredInput(InputCommand);

#[derive(Resource, Default)]
struct TestWelcome(Option<ServerWelcome>);

#[derive(Resource, Default)]
struct TestLocalPlayer(Option<Entity>);

#[derive(Component)]
struct TestClientEndpoint;

fn build_headless_server(conditioner: Option<LinkConditionerConfig>) -> (App, SocketAddr) {
    let mut server = App::new();
    server.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoServerPlugin {
            config: MmoServerConfig {
                bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                world_seed: DEFAULT_WORLD_SEED,
                link_conditioner: conditioner,
                ..Default::default()
            },
        },
    ));
    server.finish();
    server.cleanup();

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        server.update();
        if let Some(addr) = server.world().resource::<ServerBoundAddr>().0 {
            return (server, addr);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("server failed to bind ephemeral UDP port");
}

fn build_headless_client(
    server_addr: SocketAddr,
    client_id: u64,
    display_name: &str,
    conditioner: Option<LinkConditionerConfig>,
) -> App {
    let name = display_name.to_string();
    let mut client = App::new();
    client
        .add_plugins((
            MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
            StatesPlugin,
            ClientPlugins {
                tick_duration: sim_tick_duration(),
            },
            MmoProtocolPlugin,
            MmoSimPlugin {
                world_seed: DEFAULT_WORLD_SEED,
            },
        ))
        .insert_resource(SimTickDrivenExternally)
        .init_resource::<PredictionManager>()
        .init_resource::<TestDesiredInput>()
        .init_resource::<TestWelcome>()
        .init_resource::<TestLocalPlayer>()
        .add_systems(Startup, move |mut commands: Commands| {
            let auth = Authentication::Manual {
                server_addr,
                client_id,
                private_key: DEV_PRIVATE_KEY,
                protocol_id: PROTOCOL_ID,
            };
            let netcode = NetcodeClient::new(auth, NetcodeConfig::default())
                .expect("build NetcodeClient");
            let mut link = Link::default();
            if let Some(cfg) = &conditioner {
                link = link.with_conditioner(RecvLinkConditioner::new(cfg.clone()));
            }
            let entity = commands
                .spawn((
                    TestClientEndpoint,
                    netcode,
                    LocalAddr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
                    UdpIo::default(),
                    link,
                    ReplicationReceiver,
                ))
                .id();
            commands.trigger(Connect { entity });
        })
        .add_observer(
            move |trigger: On<Add<Connected>>,
                  mut senders: Query<&mut MessageSender<ClientHello>, With<TestClientEndpoint>>| {
                if let Ok(mut sender) = senders.get_mut(trigger.entity) {
                    sender.send::<ControlChannel>(ClientHello {
                        protocol_version: PROTOCOL_VERSION,
                        display_name: name.clone(),
                    });
                }
            },
        )
        .add_observer(
            |trigger: On<Add<Predicted>>,
             mut commands: Commands,
             mut local: ResMut<TestLocalPlayer>,
             query: Query<&CharacterState, With<Controlled>>| {
                if let Ok(state) = query.get(trigger.entity) {
                    local.0 = Some(trigger.entity);
                    commands.entity(trigger.entity).insert((
                        InputMarker::<InputCommand>::default(),
                        ActionState::<InputCommand>::default(),
                        PendingInput::default(),
                        Transform::from_translation(state.position),
                    ));
                }
            },
        )
        .add_systems(
            FixedPreUpdate,
            (
                (|timeline: Res<LocalTimeline>, mut sim_tick: ResMut<SimTick>| {
                    sim_tick.0 = Tick::new(u64::from(timeline.tick().0));
                })
                .in_set(SimPreSet::SyncTick),
                (|desired: Res<TestDesiredInput>,
                  mut q: Query<
                    &mut ActionState<InputCommand>,
                    With<InputMarker<InputCommand>>,
                >| {
                    for mut action in &mut q {
                        action.0 = desired.0;
                    }
                })
                .in_set(InputSystems::WriteClientInputs),
            ),
        )
        .add_systems(
            FixedUpdate,
            (|mut q: Query<(&ActionState<InputCommand>, &mut PendingInput), With<Predicted>>| {
                for (action, mut pending) in &mut q {
                    pending.0 = action.0;
                }
            })
            .in_set(SimSet::Input),
        )
        .add_systems(
            Update,
            |mut welcome: ResMut<TestWelcome>,
             mut receivers: Query<&mut MessageReceiver<ServerWelcome>, With<TestClientEndpoint>>| {
                for mut recv in &mut receivers {
                    for msg in recv.receive() {
                        welcome.0 = Some(msg);
                    }
                }
            },
        );

    client.finish();
    client.cleanup();
    client
}

fn step_apps_for(apps: &mut [&mut App], duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        for app in apps.iter_mut() {
            app.update();
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn server_player_state(server: &mut App, entity_id: EntityId) -> Option<CharacterState> {
    let world = server.world_mut();
    let mut query = world.query::<(&NetEntityId, &CharacterState)>();
    query
        .iter(world)
        .find(|(id, _)| id.0 == entity_id)
        .map(|(_, state)| *state)
}

fn client_predicted_state(client: &mut App) -> Option<CharacterState> {
    let entity = client.world().resource::<TestLocalPlayer>().0?;
    client.world().get::<CharacterState>(entity).copied()
}

fn client_interpolated_state(client: &mut App, target_id: EntityId) -> Option<CharacterState> {
    let world = client.world_mut();
    let mut query = world.query_filtered::<(&NetEntityId, &CharacterState), With<Interpolated>>();
    query
        .iter(world)
        .find(|(id, _)| id.0 == target_id)
        .map(|(_, state)| *state)
}

fn client_interpolated_name(client: &mut App, target_id: EntityId) -> Option<String> {
    let world = client.world_mut();
    let mut query = world.query_filtered::<(&NetEntityId, &PlayerAppearance), With<Interpolated>>();
    query
        .iter(world)
        .find(|(id, _)| id.0 == target_id)
        .map(|(_, appearance)| appearance.display_name.clone())
}

#[test]
fn two_clients_connect_move_jump_and_replicate_state() {
    let (mut server, server_addr) = build_headless_server(None);
    let mut client1 = build_headless_client(server_addr, 1, "Arthas", None);
    let mut client2 = build_headless_client(server_addr, 2, "Jaina", None);

    // Wait for handshake, ServerWelcome, Predicted local player, and Interpolated remote player.
    let deadline = Instant::now() + Duration::from_secs(5);
    let (c1_id, c2_id) = loop {
        server.update();
        client1.update();
        client2.update();

        let w1 = client1.world().resource::<TestWelcome>().0.clone();
        let w2 = client2.world().resource::<TestWelcome>().0.clone();
        if let (Some(w1), Some(w2)) = (w1, w2) {
            let p1 = client_predicted_state(&mut client1);
            let p2 = client_predicted_state(&mut client2);
            let r1_sees_2 = client_interpolated_state(&mut client1, w2.player_entity_id);
            let r2_sees_1 = client_interpolated_state(&mut client2, w1.player_entity_id);
            if p1.is_some() && p2.is_some() && r1_sees_2.is_some() && r2_sees_1.is_some() {
                break (w1.player_entity_id, w2.player_entity_id);
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for both clients to connect and replicate each other"
        );
        std::thread::sleep(Duration::from_millis(8));
    };

    let c1_start = server_player_state(&mut server, c1_id).unwrap();
    let c2_start = server_player_state(&mut server, c2_id).unwrap();

    // Client 1 runs forward (-Z) and jumps; Client 2 runs right (+X).
    client1.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand {
        move_forward: 1.0,
        move_right: 0.0,
        yaw: 0.0,
        jump: true,
    };
    client2.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand {
        move_forward: 0.0,
        move_right: 1.0,
        yaw: 0.0,
        jump: false,
    };
    step_apps_for(
        &mut [&mut server, &mut client1, &mut client2],
        Duration::from_millis(120),
    );

    // Release jump on Client 1 while keeping both moving.
    client1
        .world_mut()
        .resource_mut::<TestDesiredInput>()
        .0
        .jump = false;
    step_apps_for(
        &mut [&mut server, &mut client1, &mut client2],
        Duration::from_millis(750),
    );

    // Stop both clients and let replication + interpolation settle.
    client1.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand::default();
    client2.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand::default();
    step_apps_for(
        &mut [&mut server, &mut client1, &mut client2],
        Duration::from_millis(600),
    );

    let s1 = server_player_state(&mut server, c1_id).unwrap();
    let s2 = server_player_state(&mut server, c2_id).unwrap();
    let p1 = client_predicted_state(&mut client1).unwrap();
    let p2 = client_predicted_state(&mut client2).unwrap();
    let c1_remote_2 = client_interpolated_state(&mut client1, c2_id).unwrap();
    let c2_remote_1 = client_interpolated_state(&mut client2, c1_id).unwrap();

    // 1. Both players moved substantially on the authoritative server.
    assert!(
        s1.position.z < c1_start.position.z - 2.0,
        "client 1 should have moved along -Z on server: start={:?}, end={:?}",
        c1_start.position,
        s1.position
    );
    assert!(
        s2.position.x > c2_start.position.x + 2.0,
        "client 2 should have moved along +X on server: start={:?}, end={:?}",
        c2_start.position,
        s2.position
    );

    // 2. Local Predicted states match authoritative server truth.
    assert!(
        p1.position.distance(s1.position) < 0.05,
        "client 1 predicted {:?} diverged from server {:?}",
        p1.position,
        s1.position
    );
    assert!(
        p2.position.distance(s2.position) < 0.05,
        "client 2 predicted {:?} diverged from server {:?}",
        p2.position,
        s2.position
    );

    // 3. Remote Interpolated states replicate across clients accurately.
    assert!(
        c1_remote_2.position.distance(s2.position) < 0.15,
        "client 1 interpolated copy of client 2 {:?} diverged from server {:?}",
        c1_remote_2.position,
        s2.position
    );
    assert!(
        c2_remote_1.position.distance(s1.position) < 0.15,
        "client 2 interpolated copy of client 1 {:?} diverged from server {:?}",
        c2_remote_1.position,
        s1.position
    );

    // 4. ClientHello updated replicated display names without clobbering the other player.
    assert_eq!(
        client_interpolated_name(&mut client1, c2_id).as_deref(),
        Some("Jaina")
    );
    assert_eq!(
        client_interpolated_name(&mut client2, c1_id).as_deref(),
        Some("Arthas")
    );
}

#[test]
fn link_conditioner_prediction_convergence_and_forced_correction() {
    // Symmetric one-way conditioner: 50ms latency +/- 10ms jitter + 2.5% loss each way
    // ~= 100ms RTT +/- 20ms jitter + ~5% round-trip packet loss.
    let one_way = LinkConditionerConfig::default()
        .with_incoming_latency(Duration::from_millis(50))
        .with_incoming_jitter(Duration::from_millis(10))
        .with_fixed_loss(0.025);

    let (mut server, server_addr) = build_headless_server(Some(one_way.clone()));
    let mut client = build_headless_client(server_addr, 42, "Thrall", Some(one_way));

    // Wait for connection, sync, and Predicted player spawn under simulated 100ms RTT.
    let deadline = Instant::now() + Duration::from_secs(8);
    let player_id = loop {
        server.update();
        client.update();

        if let Some(welcome) = client.world().resource::<TestWelcome>().0.clone()
            && client_predicted_state(&mut client).is_some()
        {
            break welcome.player_entity_id;
        }
        assert!(
            Instant::now() < deadline,
            "timed out connecting client under 100ms RTT LinkConditioner"
        );
        std::thread::sleep(Duration::from_millis(8));
    };

    let start_pos = server_player_state(&mut server, player_id)
        .unwrap()
        .position;

    // Move forward under latency, jitter, and packet loss.
    client.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand {
        move_forward: 1.0,
        move_right: 0.0,
        yaw: 0.0,
        jump: false,
    };
    step_apps_for(&mut [&mut server, &mut client], Duration::from_millis(1100));

    // Stop and let delayed/dropped packets settle and reconcile.
    client.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand::default();
    step_apps_for(&mut [&mut server, &mut client], Duration::from_millis(900));

    let server_after_move = server_player_state(&mut server, player_id).unwrap();
    let client_after_move = client_predicted_state(&mut client).unwrap();

    assert!(
        server_after_move.position.z < start_pos.z - 2.0,
        "player should have moved under conditioned link: start={:?}, end={:?}",
        start_pos,
        server_after_move.position
    );
    assert!(
        client_after_move
            .position
            .distance(server_after_move.position)
            < 0.05,
        "predicted position {:?} should converge within 0.05m of server {:?} under 100ms RTT + 5% loss",
        client_after_move.position,
        server_after_move.position
    );

    // Forced server correction (simulate authoritative teleport / knockback override).
    let forced_pos = server_after_move.position + Vec3::new(-3.5, 0.0, 0.0);
    {
        let world = server.world_mut();
        let mut q = world.query::<(&NetEntityId, &mut CharacterState, &mut Transform)>();
        for (id, mut state, mut transform) in q.iter_mut(world) {
            if id.0 == player_id {
                state.position = forced_pos;
                transform.translation = forced_pos;
            }
        }
    }

    step_apps_for(&mut [&mut server, &mut client], Duration::from_millis(800));

    let server_after_override = server_player_state(&mut server, player_id).unwrap();
    let client_after_override = client_predicted_state(&mut client).unwrap();
    assert!(
        client_after_override
            .position
            .distance(server_after_override.position)
            < 0.05,
        "client predicted position {:?} failed to reconcile forced server correction {:?}",
        client_after_override.position,
        server_after_override.position
    );
}

#[test]
fn two_clients_ride_moving_ship_under_link_conditioner_without_sliding() {
    // Symmetric one-way conditioner: ~100ms RTT +/- 20ms jitter + ~5% round-trip loss.
    let one_way = LinkConditionerConfig::default()
        .with_incoming_latency(Duration::from_millis(50))
        .with_incoming_jitter(Duration::from_millis(10))
        .with_fixed_loss(0.025);

    let (mut server, server_addr) = build_headless_server(Some(one_way.clone()));
    let mut client1 = build_headless_client(server_addr, 101, "Varian", Some(one_way.clone()));
    let mut client2 = build_headless_client(server_addr, 102, "Anduin", Some(one_way));

    // Wait for both clients to connect, synchronize timelines, and see each other.
    let deadline = Instant::now() + Duration::from_secs(8);
    let (c1_id, c2_id) = loop {
        server.update();
        client1.update();
        client2.update();

        let w1 = client1.world().resource::<TestWelcome>().0.clone();
        let w2 = client2.world().resource::<TestWelcome>().0.clone();
        if let (Some(w1), Some(w2)) = (w1, w2) {
            let p1 = client_predicted_state(&mut client1);
            let p2 = client_predicted_state(&mut client2);
            let r1_sees_2 = client_interpolated_state(&mut client1, w2.player_entity_id);
            let r2_sees_1 = client_interpolated_state(&mut client2, w1.player_entity_id);
            if p1.is_some() && p2.is_some() && r1_sees_2.is_some() && r2_sees_1.is_some() {
                break (w1.player_entity_id, w2.player_entity_id);
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for two clients to connect under 100ms RTT"
        );
        std::thread::sleep(Duration::from_millis(8));
    };

    let ship_id = TransportId::new(2);

    // Advance the server's timeline just past the 6s dock dwell so the Stormwind Ferry is actively
    // departing and cruising/climbing/turning! Both clients automatically stay locked to the
    // server's timeline once boarded. Wait — instead of jumping timelines mid-connection, place
    // both players onto the docked Stormwind Ferry deck on the server and wait until it departs!
    let ship_pose_0 = server
        .world()
        .resource::<ActiveTransports>()
        .curr_pose(ship_id)
        .expect("Stormwind Ferry active on server");
    let c1_local = Vec3::new(
        -1.0,
        mmo_protocol::CHARACTER_HALF_HEIGHT + mmo_protocol::SKIN_WIDTH,
        -1.0,
    );
    let c2_local = Vec3::new(
        1.0,
        mmo_protocol::CHARACTER_HALF_HEIGHT + mmo_protocol::SKIN_WIDTH,
        -1.0,
    );
    {
        let world = server.world_mut();
        let mut q = world.query::<(&NetEntityId, &mut CharacterState, &mut Transform)>();
        for (id, mut state, mut tf) in q.iter_mut(world) {
            let local = if id.0 == c1_id {
                Some(c1_local)
            } else if id.0 == c2_id {
                Some(c2_local)
            } else {
                None
            };
            if let Some(local_pos) = local {
                let world_pos = ship_pose_0.transform_point(local_pos);
                *state = CharacterState {
                    position: world_pos,
                    velocity: Vec3::ZERO,
                    yaw: 0.0,
                    grounded: true,
                    standing_on: Some(ship_id),
                    transport_local_pos: local_pos,
                    transport_local_yaw: 0.0,
                };
                tf.translation = world_pos;
            }
        }
    }

    // Let forced board placement replicate and reconcile while docked.
    step_apps_for(
        &mut [&mut server, &mut client1, &mut client2],
        Duration::from_millis(500),
    );

    let start_ship_pos = server
        .world()
        .resource::<ActiveTransports>()
        .curr_pose(ship_id)
        .unwrap()
        .translation;

    // Wait until the Stormwind Ferry departs its 6s dock dwell and cruises meaningfully in 3D
    // (> 6m horizontally and > 1.5m vertically). While cruising, Client 2 walks across the deck!
    let cruise_deadline = Instant::now() + Duration::from_secs(12);
    let mut c2_walked = false;
    loop {
        server.update();
        client1.update();
        client2.update();

        let curr_ship_pos = server
            .world()
            .resource::<ActiveTransports>()
            .curr_pose(ship_id)
            .unwrap()
            .translation;
        let ship_traveled = curr_ship_pos.distance(start_ship_pos);
        if ship_traveled > 1.5 && !c2_walked {
            // Walk left on deck for a short burst while the ship is cruising & turning.
            client2.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand {
                move_right: -0.6,
                ..Default::default()
            };
            c2_walked = true;
        }
        if ship_traveled > 5.0 && c2_walked {
            client2.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand::default();
        }
        if ship_traveled > 8.5 && (curr_ship_pos.y - start_ship_pos.y) > 2.0 {
            break;
        }
        assert!(
            Instant::now() < cruise_deadline,
            "timed out waiting for Stormwind Ferry to depart and cruise (traveled={ship_traveled:.2}m)"
        );
        std::thread::sleep(Duration::from_millis(8));
    }

    // Keep riding smoothly while stopping input so delayed packets settle under 100ms RTT.
    client2.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand::default();
    step_apps_for(
        &mut [&mut server, &mut client1, &mut client2],
        Duration::from_millis(650),
    );

    let s1 = server_player_state(&mut server, c1_id).unwrap();
    let s2 = server_player_state(&mut server, c2_id).unwrap();
    let p1 = client_predicted_state(&mut client1).unwrap();
    let p2 = client_predicted_state(&mut client2).unwrap();
    let c1_remote_2 = client_interpolated_state(&mut client1, c2_id).unwrap();
    let c2_remote_1 = client_interpolated_state(&mut client2, c1_id).unwrap();

    // 1. Both players stayed firmly aboard the cruising ship on the authoritative server.
    assert_eq!(
        s1.standing_on,
        Some(ship_id),
        "server c1 fell off ship: {s1:?}"
    );
    assert_eq!(
        s2.standing_on,
        Some(ship_id),
        "server c2 fell off ship: {s2:?}"
    );
    assert!(
        s1.position.y > start_ship_pos.y + 2.0,
        "server c1 should be riding high aboard the cruising ship, got {:?}",
        s1.position
    );

    // 2. Local Predicted clients converge tightly in transport-local coordinates under 100ms RTT!
    assert_eq!(
        p1.standing_on,
        Some(ship_id),
        "predicted c1 detached: {p1:?}"
    );
    assert_eq!(
        p2.standing_on,
        Some(ship_id),
        "predicted c2 detached: {p2:?}"
    );
    assert!(
        p1.transport_local_pos.distance(s1.transport_local_pos) < 0.08,
        "c1 predicted local {:?} diverged from server local {:?}",
        p1.transport_local_pos,
        s1.transport_local_pos
    );
    assert!(
        p2.transport_local_pos.distance(s2.transport_local_pos) < 0.12,
        "c2 predicted local {:?} diverged from server local {:?}",
        p2.transport_local_pos,
        s2.transport_local_pos
    );

    // 3. Remote Interpolated states preserve transport attachment AND deck-local coordinates
    //    (zero deck sliding or stern lag under 100ms RTT + 5% packet loss!).
    assert_eq!(
        c1_remote_2.standing_on,
        Some(ship_id),
        "c1 remote view of c2 must stay attached to ship: {c1_remote_2:?}"
    );
    assert_eq!(
        c2_remote_1.standing_on,
        Some(ship_id),
        "c2 remote view of c1 must stay attached to ship: {c2_remote_1:?}"
    );
    assert!(
        c1_remote_2
            .transport_local_pos
            .distance(s2.transport_local_pos)
            < 0.25,
        "c1 remote local {:?} slid relative to server local {:?}",
        c1_remote_2.transport_local_pos,
        s2.transport_local_pos
    );
    assert!(
        c2_remote_1
            .transport_local_pos
            .distance(s1.transport_local_pos)
            < 0.08,
        "c2 remote local {:?} slid relative to stationary server local {:?}",
        c2_remote_1.transport_local_pos,
        s1.transport_local_pos
    );
}

#[test]
fn reconnect_after_disconnecting_on_ship_or_mid_air_never_suspends_character() {
    let (mut server, addr) = build_headless_server(None);
    let client_id = 888_u64;
    let ship_id = TransportId::new(2);

    // 1. Connect client, place on SouthBoardingPier, and walk south onto the docked Stormwind Ferry.
    let mut client1 = build_headless_client(addr, client_id, "Sailor", None);
    let deadline = Instant::now() + Duration::from_secs(5);
    let entity_id1 = loop {
        server.update();
        client1.update();
        if let Some(w) = client1.world().resource::<TestWelcome>().0.clone()
            && client1.world().resource::<TestLocalPlayer>().0.is_some()
        {
            break w.player_entity_id;
        }
        assert!(Instant::now() < deadline, "client1 failed to connect");
        std::thread::sleep(Duration::from_millis(8));
    };

    // Place on static SouthBoardingPier so the safe static ground snapshot is recorded there.
    let pier_state = CharacterState::standing_at(-1.0, 0.30, 14.8, std::f32::consts::PI);
    {
        let world = server.world_mut();
        let mut q = world.query::<(&NetEntityId, &mut CharacterState, &mut Transform)>();
        for (id, mut st, mut tf) in q.iter_mut(world) {
            if id.0 == entity_id1 {
                *st = pier_state;
                tf.translation = pier_state.position;
            }
        }
    }
    step_apps_for(&mut [&mut server, &mut client1], Duration::from_millis(200));

    // Walk south (+Z, yaw=PI) onto the docked Stormwind Ferry.
    client1.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand {
        move_forward: 1.0,
        yaw: std::f32::consts::PI,
        ..Default::default()
    };
    step_apps_for(&mut [&mut server, &mut client1], Duration::from_millis(650));
    client1.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand::default();

    // Wait for the ferry to depart and climb well above the pier.
    let cruise_deadline = Instant::now() + Duration::from_secs(12);
    loop {
        server.update();
        client1.update();
        if let Some(st) = server_player_state(&mut server, entity_id1)
            && st.standing_on == Some(ship_id)
            && st.position.y > 3.5
        {
            break;
        }
        assert!(
            Instant::now() < cruise_deadline,
            "timed out waiting for player to cruise high aboard Stormwind Ferry"
        );
        std::thread::sleep(Duration::from_millis(8));
    }

    // Disconnect client1 while high in the air aboard the cruising ship.
    {
        let world = client1.world_mut();
        let mut q = world.query_filtered::<Entity, With<TestClientEndpoint>>();
        let conn_entity = q.single(world).unwrap();
        world.trigger(Disconnect {
            entity: conn_entity,
        });
    }
    step_apps_for(&mut [&mut server, &mut client1], Duration::from_millis(300));
    drop(client1);

    // 2. Reconnect with the same character and send ZERO movement input.
    let mut client2 = build_headless_client(addr, client_id, "Sailor", None);
    let deadline2 = Instant::now() + Duration::from_secs(5);
    let entity_id2 = loop {
        server.update();
        client2.update();
        if let Some(w) = client2.world().resource::<TestWelcome>().0.clone()
            && client2.world().resource::<TestLocalPlayer>().0.is_some()
        {
            break w.player_entity_id;
        }
        assert!(Instant::now() < deadline2, "client2 failed to reconnect");
        std::thread::sleep(Duration::from_millis(8));
    };

    // Let idle ticks run with neutral input.
    step_apps_for(&mut [&mut server, &mut client2], Duration::from_millis(400));

    let restored_server = server_player_state(&mut server, entity_id2).unwrap();
    assert!(
        restored_server.grounded && restored_server.standing_on.is_none(),
        "reconnected player must settle grounded on static pier/ground without input, got {restored_server:?}"
    );
    assert!(
        restored_server.position.y < 2.0,
        "reconnected player must NOT restore at mid-voyage ship altitude, got {:?}",
        restored_server.position
    );

    // Disconnect client2 and inject a mid-air snapshot to verify that even if a persisted
    // position lacks ground support beneath it, reconnecting NEVER hangs in mid-air until input.
    {
        let world = client2.world_mut();
        let mut q = world.query_filtered::<Entity, With<TestClientEndpoint>>();
        let conn_entity = q.single(world).unwrap();
        world.trigger(Disconnect {
            entity: conn_entity,
        });
    }
    step_apps_for(&mut [&mut server, &mut client2], Duration::from_millis(300));
    drop(client2);

    {
        let mut reg = server
            .world_mut()
            .resource_mut::<InMemoryCharacterRegistry>();
        let mut snap = reg
            .get(CharacterId::new(client_id))
            .expect("existing snapshot")
            .clone();
        snap.position = Vec3::new(0.0, 6.5, 0.0);
        reg.save_fenced(snap).expect("save mid-air test snapshot");
    }

    let mut client3 = build_headless_client(addr, client_id, "Sailor", None);
    let deadline3 = Instant::now() + Duration::from_secs(5);
    let entity_id3 = loop {
        server.update();
        client3.update();
        if let Some(w) = client3.world().resource::<TestWelcome>().0.clone()
            && client3.world().resource::<TestLocalPlayer>().0.is_some()
        {
            break w.player_entity_id;
        }
        assert!(Instant::now() < deadline3, "client3 failed to reconnect");
        std::thread::sleep(Duration::from_millis(8));
    };

    // Keep movement input completely neutral — gravity must still pull the character down!
    step_apps_for(
        &mut [&mut server, &mut client3],
        Duration::from_millis(1200),
    );

    let landed_server = server_player_state(&mut server, entity_id3).unwrap();
    let landed_client = client_predicted_state(&mut client3).unwrap();
    assert!(
        landed_server.grounded && landed_server.position.y < 1.2,
        "mid-air reconnected character must fall immediately under gravity without input, got {landed_server:?}"
    );
    assert!(
        landed_client.grounded && landed_client.position.y < 1.2,
        "client predicted state must also fall and land without input, got {landed_client:?}"
    );
}
