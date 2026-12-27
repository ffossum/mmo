use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use bevy::time::TimeUpdateStrategy;
use lightyear::prelude::client::input::InputSystems;
use lightyear::prelude::client::*;
use lightyear::prelude::input::native::{ActionState, InputMarker};
use lightyear::prelude::*;
use mmo_protocol::{
    AbilityId, ActionError, AimData, CastState, CharacterState, ClientHello, CombatChannel,
    CombatEvent, CombatEventKind, CombatVitals, ControlChannel, DEV_PRIVATE_KEY, EnemyTelegraph,
    EntityId, Faction, InputCommand, MmoProtocolPlugin, NetEntityId, PROTOCOL_ID, PROTOCOL_VERSION,
    PlayerAppearance, ServerWelcome, UnitFaction, UpdateCastAimRequest, UseAbilityRequest,
    sim_tick_duration,
};
use mmo_server::{MmoServerConfig, MmoServerPlugin, ServerBoundAddr};
use mmo_sim::{
    DEFAULT_WORLD_SEED, MmoSimPlugin, PROJECTILE_MUZZLE_OFFSET_Y, PendingInput, SimSet, yaw_toward,
};

#[derive(Resource, Default)]
struct TestDesiredInput(InputCommand);

#[derive(Resource, Default)]
struct TestWelcome(Option<ServerWelcome>);

#[derive(Resource, Default)]
struct TestLocalPlayer(Option<Entity>);

#[derive(Resource, Default)]
struct TestCombatInbox {
    events: Vec<CombatEvent>,
    errors: Vec<ActionError>,
}

#[derive(Component)]
struct TestClientEndpoint;

fn build_server() -> (App, SocketAddr) {
    let mut server = App::new();
    server.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoServerPlugin {
            config: MmoServerConfig {
                bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                world_seed: DEFAULT_WORLD_SEED,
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

fn build_client(server_addr: SocketAddr, client_id: u64, display_name: &str) -> App {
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
        .init_resource::<PredictionManager>()
        .init_resource::<TestDesiredInput>()
        .init_resource::<TestWelcome>()
        .init_resource::<TestLocalPlayer>()
        .init_resource::<TestCombatInbox>()
        .add_systems(Startup, move |mut commands: Commands| {
            let auth = Authentication::Manual {
                server_addr,
                client_id,
                private_key: DEV_PRIVATE_KEY,
                protocol_id: PROTOCOL_ID,
            };
            let netcode = NetcodeClient::new(auth, NetcodeConfig::default())
                .expect("build NetcodeClient");
            let entity = commands
                .spawn((
                    TestClientEndpoint,
                    netcode,
                    LocalAddr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
                    UdpIo::default(),
                    Link::default(),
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
            (|desired: Res<TestDesiredInput>,
              mut q: Query<&mut ActionState<InputCommand>, With<InputMarker<InputCommand>>>| {
                for mut action in &mut q {
                    action.0 = desired.0;
                }
            })
            .in_set(InputSystems::WriteClientInputs),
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
            (
                |mut welcome: ResMut<TestWelcome>,
                 mut receivers: Query<
                    &mut MessageReceiver<ServerWelcome>,
                    With<TestClientEndpoint>,
                >| {
                    for mut recv in &mut receivers {
                        for msg in recv.receive() {
                            welcome.0 = Some(msg);
                        }
                    }
                },
                |mut inbox: ResMut<TestCombatInbox>,
                 mut event_rxs: Query<
                    &mut MessageReceiver<CombatEvent>,
                    With<TestClientEndpoint>,
                >,
                 mut error_rxs: Query<
                    &mut MessageReceiver<ActionError>,
                    With<TestClientEndpoint>,
                >| {
                    for mut ev_rx in &mut event_rxs {
                        inbox.events.extend(ev_rx.receive());
                    }
                    for mut err_rx in &mut error_rxs {
                        inbox.errors.extend(err_rx.receive());
                    }
                },
            ),
        );

    client.finish();
    client.cleanup();
    client
}

fn step_pair(server: &mut App, client: &mut App, duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        server.update();
        client.update();
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn server_unit_hp(server: &mut App, entity_id: EntityId) -> Option<u32> {
    let world = server.world_mut();
    let mut q = world.query::<(&NetEntityId, &CombatVitals)>();
    q.iter(world)
        .find(|(id, _)| id.0 == entity_id)
        .map(|(_, v)| v.hp)
}

#[test]
fn aimed_skillshots_hit_when_aimed_miss_when_wide_and_steer_during_cast() {
    let (mut server, addr) = build_server();
    let mut client = build_client(addr, 9, "Ranger");

    // 1. Wait for connection, player spawn, and Training Dummy replication.
    let deadline = Instant::now() + Duration::from_secs(5);
    let (dummy_id, dummy_pos, player_pos) = loop {
        server.update();
        client.update();

        let local = client.world().resource::<TestLocalPlayer>().0;
        let p_pos = local.and_then(|e| client.world().get::<CharacterState>(e).map(|s| s.position));
        let dummy = {
            let world = client.world_mut();
            let mut q = world.query_filtered::<(
                &NetEntityId,
                &CharacterState,
                &UnitFaction,
                &CombatVitals,
            ), With<Interpolated>>();
            q.iter(world)
                .find(|(_, _, f, _)| f.0 == Faction::TrainingDummy)
                .map(|(id, st, _, _)| (id.0, st.position))
        };

        if let (Some(p_pos), Some((d_id, d_pos))) = (p_pos, dummy) {
            break (d_id, d_pos, p_pos);
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for client spawn & Training Dummy replication"
        );
        std::thread::sleep(Duration::from_millis(8));
    };

    let dummy_hp_initial = server_unit_hp(&mut server, dummy_id).unwrap();

    // 2. Fire Quick Bolt deliberately wide (+Z, away from Training Dummy) -> MUST MISS!
    {
        let world = client.world_mut();
        let mut q = world
            .query_filtered::<&mut MessageSender<UseAbilityRequest>, With<TestClientEndpoint>>();
        q.single_mut(world)
            .unwrap()
            .send::<CombatChannel>(UseAbilityRequest {
                ability: AbilityId::Smite,
                aim: AimData {
                    yaw: std::f32::consts::PI,
                    direction: Vec3::Z,
                    ground_point: player_pos + Vec3::Z * 10.0,
                },
            });
    }
    step_pair(&mut server, &mut client, Duration::from_millis(900));
    assert_eq!(
        server_unit_hp(&mut server, dummy_id),
        Some(dummy_hp_initial),
        "skillshot aimed away from Training Dummy must miss completely"
    );

    // 3. Cast Fireball starting with a wide aim, then steer live aim onto Training Dummy mid-cast!
    let muzzle = player_pos + Vec3::Y * PROJECTILE_MUZZLE_OFFSET_Y;
    let to_dummy = (dummy_pos + Vec3::Y * PROJECTILE_MUZZLE_OFFSET_Y - muzzle).normalize();
    let dummy_yaw = yaw_toward(player_pos, dummy_pos).unwrap();

    {
        let world = client.world_mut();
        let mut q = world
            .query_filtered::<&mut MessageSender<UseAbilityRequest>, With<TestClientEndpoint>>();
        q.single_mut(world)
            .unwrap()
            .send::<CombatChannel>(UseAbilityRequest {
                ability: AbilityId::Fireball,
                aim: AimData {
                    yaw: std::f32::consts::PI,
                    direction: Vec3::Z,
                    ground_point: player_pos + Vec3::Z * 10.0,
                },
            });
    }
    step_pair(&mut server, &mut client, Duration::from_millis(250));

    let local_entity = client.world().resource::<TestLocalPlayer>().0.unwrap();
    assert!(
        client
            .world()
            .get::<CastState>(local_entity)
            .is_some_and(|c| c.0.is_some()),
        "Fireball cast bar should replicate as active"
    );

    // Steer aim directly onto the Training Dummy mid-cast!
    {
        let world = client.world_mut();
        let mut q = world
            .query_filtered::<&mut MessageSender<UpdateCastAimRequest>, With<TestClientEndpoint>>();
        q.single_mut(world)
            .unwrap()
            .send::<CombatChannel>(UpdateCastAimRequest {
                aim: AimData {
                    yaw: dummy_yaw,
                    direction: to_dummy,
                    ground_point: dummy_pos,
                },
            });
    }

    // Wait for cast release + 3D projectile flight (~9m at 24 m/s = ~0.38s) + replication.
    step_pair(&mut server, &mut client, Duration::from_millis(1900));

    let dummy_hp_after = server_unit_hp(&mut server, dummy_id).unwrap();
    assert_eq!(
        dummy_hp_initial - dummy_hp_after,
        AbilityId::Fireball.spec().amount,
        "steered Fireball projectile must collide with Training Dummy and deal exact damage"
    );

    let impact_seen = client
        .world()
        .resource::<TestCombatInbox>()
        .events
        .iter()
        .any(|e| {
            matches!(
                e.kind,
                CombatEventKind::ProjectileImpact {
                    ability: AbilityId::Fireball,
                    ..
                }
            )
        });
    assert!(
        impact_seen,
        "client should receive authoritative CombatEventKind::ProjectileImpact"
    );

    // 4. Verify 200ms server-side input buffer: fire Strike (triggers 0.6s GCD), wait 0.48s
    // (~120ms remaining on GCD -> inside 200ms buffer window), press Quick Bolt aimed at dummy,
    // and verify it fires seamlessly with ZERO OnGcd error and deals Quick Bolt damage!
    client
        .world_mut()
        .resource_mut::<TestCombatInbox>()
        .errors
        .clear();
    let hp_before_buffer = server_unit_hp(&mut server, dummy_id).unwrap();
    {
        let world = client.world_mut();
        let mut q = world
            .query_filtered::<&mut MessageSender<UseAbilityRequest>, With<TestClientEndpoint>>();
        q.single_mut(world)
            .unwrap()
            .send::<CombatChannel>(UseAbilityRequest {
                ability: AbilityId::Strike,
                aim: AimData {
                    yaw: dummy_yaw,
                    direction: to_dummy,
                    ground_point: dummy_pos,
                },
            });
    }
    step_pair(&mut server, &mut client, Duration::from_millis(480));
    {
        let world = client.world_mut();
        let mut q = world
            .query_filtered::<&mut MessageSender<UseAbilityRequest>, With<TestClientEndpoint>>();
        q.single_mut(world)
            .unwrap()
            .send::<CombatChannel>(UseAbilityRequest {
                ability: AbilityId::Smite,
                aim: AimData {
                    yaw: dummy_yaw,
                    direction: to_dummy,
                    ground_point: dummy_pos,
                },
            });
    }
    step_pair(&mut server, &mut client, Duration::from_millis(900));

    let gcd_err = client
        .world()
        .resource::<TestCombatInbox>()
        .errors
        .iter()
        .any(|e| e.reason == mmo_protocol::ActionErrorKind::OnGcd);
    assert!(
        !gcd_err,
        "ability pressed inside 200ms buffer window must queue instead of failing with OnGcd"
    );
    let hp_after_buffer = server_unit_hp(&mut server, dummy_id).unwrap();
    assert_eq!(
        hp_before_buffer - hp_after_buffer,
        AbilityId::Smite.spec().amount,
        "buffered Quick Bolt must fire immediately when GCD ends and hit Training Dummy"
    );
}

#[test]
fn cave_lurker_ignores_player_on_cave_roof_and_aggros_inside_cave() {
    let mut server = App::new();
    server.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoServerPlugin {
            config: MmoServerConfig {
                bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                world_seed: DEFAULT_WORLD_SEED,
                ..Default::default()
            },
        },
    ));
    let fixed_step = server.world().resource::<Time<Fixed>>().timestep();
    server.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
    server.finish();
    server.cleanup();
    server.update();
    server.update();

    // Spawn a test player directly ON TOP of the North Cave roof above Cave Lurker (0, 0.15, -30).
    let roof_state = CharacterState::standing_at(0.0, 5.6, -30.0, 0.0);
    let player_entity = server
        .world_mut()
        .spawn((
            NetEntityId(EntityId(999)),
            UnitFaction(Faction::Player),
            CombatVitals::player_default(),
            roof_state,
            PendingInput::default(),
            Transform::from_translation(roof_state.position),
        ))
        .id();

    for _ in 0..45 {
        server.update();
    }

    let cave_lurker_status = |world: &mut World| -> (bool, bool) {
        let mut q = world.query::<(&PlayerAppearance, &CombatVitals, &EnemyTelegraph)>();
        let (_, vitals, tel) = q
            .iter(world)
            .find(|(app, _, _)| app.display_name == "Cave Lurker")
            .expect("Cave Lurker spawned");
        (vitals.in_combat, tel.0.is_some())
    };

    let (in_combat_on_roof, telegraph_on_roof) = cave_lurker_status(server.world_mut());
    assert!(
        !in_combat_on_roof && !telegraph_on_roof,
        "Cave Lurker must NOT see, aggro, or attack a player walking on top of the cave roof"
    );

    // Now place the player INSIDE the cave chamber within Cave Lurker's sight & aggro radius.
    let inside_state = CharacterState::standing_at(0.0, 0.15, -26.0, 0.0);
    {
        let mut ent = server.world_mut().entity_mut(player_entity);
        *ent.get_mut::<CharacterState>().unwrap() = inside_state;
        ent.get_mut::<Transform>().unwrap().translation = inside_state.position;
    }

    for _ in 0..10 {
        server.update();
    }

    let (in_combat_inside, _) = cave_lurker_status(server.world_mut());
    assert!(
        in_combat_inside,
        "Cave Lurker should aggro when a player walks into the cave chamber with clear LoS"
    );
}
