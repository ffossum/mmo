use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use lightyear::prelude::client::input::InputSystems;
use lightyear::prelude::client::*;
use lightyear::prelude::input::native::{ActionState, InputMarker};
use lightyear::prelude::*;
use mmo_protocol::{
    AbilityId, ActionError, ActionErrorKind, CancelCastRequest, CastState, CharacterState,
    ClientHello, CombatChannel, CombatEvent, CombatEventKind, CombatVitals, ControlChannel,
    CurrentTarget, DEV_PRIVATE_KEY, EntityId, Faction, InputCommand, MmoProtocolPlugin,
    NetEntityId, PROTOCOL_ID, PROTOCOL_VERSION, ServerWelcome, SetTargetRequest, UnitFaction,
    UseAbilityRequest, sim_tick_duration,
};
use mmo_server::{MmoServerConfig, MmoServerPlugin, ServerBoundAddr};
use mmo_sim::{DEFAULT_WORLD_SEED, MmoSimPlugin, PendingInput, SimSet, yaw_toward};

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
                 mut event_rxs: Query<&mut MessageReceiver<CombatEvent>, With<TestClientEndpoint>>,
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

#[test]
fn tab_target_fireball_interrupt_and_completion_replicate_authoritatively() {
    let (mut server, addr) = build_server();
    let mut client = build_client(addr, 7, "Mage");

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

    // 2. Face the Training Dummy and set authoritative target.
    let face_yaw = yaw_toward(player_pos, dummy_pos).unwrap();
    client.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand {
        yaw: face_yaw,
        ..Default::default()
    };
    {
        let world = client.world_mut();
        let mut q = world
            .query_filtered::<&mut MessageSender<SetTargetRequest>, With<TestClientEndpoint>>();
        q.single_mut(world)
            .unwrap()
            .send::<CombatChannel>(SetTargetRequest {
                target_id: Some(dummy_id),
            });
    }
    step_pair(&mut server, &mut client, Duration::from_millis(350));

    let local_entity = client.world().resource::<TestLocalPlayer>().0.unwrap();
    let player_id = client
        .world()
        .resource::<TestWelcome>()
        .0
        .as_ref()
        .unwrap()
        .player_entity_id;
    let server_target = {
        let world = server.world_mut();
        let mut q = world.query::<(&NetEntityId, &CurrentTarget)>();
        q.iter(world)
            .find(|(id, _)| id.0 == player_id)
            .map(|(_, t)| *t)
    };
    assert_eq!(
        server_target,
        Some(CurrentTarget(Some(dummy_id))),
        "server should have updated authoritative CurrentTarget on player {player_id}"
    );
    assert_eq!(
        client.world().get::<CurrentTarget>(local_entity).copied(),
        Some(CurrentTarget(Some(dummy_id))),
        "server should replicate authoritative CurrentTarget back to client"
    );

    // 3. Start casting Fireball, then explicitly cancel it via CancelCastRequest (Esc).
    {
        let world = client.world_mut();
        let mut q = world
            .query_filtered::<&mut MessageSender<UseAbilityRequest>, With<TestClientEndpoint>>();
        q.single_mut(world)
            .unwrap()
            .send::<CombatChannel>(UseAbilityRequest {
                ability: AbilityId::Fireball,
                target_id: Some(dummy_id),
            });
    }
    step_pair(&mut server, &mut client, Duration::from_millis(250));
    assert!(
        client
            .world()
            .get::<CastState>(local_entity)
            .is_some_and(|c| c.0.is_some()),
        "Fireball cast bar should replicate as active"
    );

    {
        let world = client.world_mut();
        let mut q = world
            .query_filtered::<&mut MessageSender<CancelCastRequest>, With<TestClientEndpoint>>();
        q.single_mut(world)
            .unwrap()
            .send::<CombatChannel>(CancelCastRequest);
    }
    step_pair(&mut server, &mut client, Duration::from_millis(250));

    let cancelled_err = client
        .world()
        .resource::<TestCombatInbox>()
        .errors
        .iter()
        .any(|e| e.reason == ActionErrorKind::Cancelled);
    assert!(
        cancelled_err,
        "explicit CancelCastRequest (Esc) must cancel the active cast"
    );

    // 4. Wait for GCD to finish, then cast Fireball WHILE MOVING at slowed backpedal speed.
    step_pair(&mut server, &mut client, Duration::from_millis(1200));
    let dummy_hp_before = server_unit_hp(&mut server, dummy_id).unwrap();

    {
        let world = client.world_mut();
        let mut q = world
            .query_filtered::<&mut MessageSender<UseAbilityRequest>, With<TestClientEndpoint>>();
        q.single_mut(world)
            .unwrap()
            .send::<CombatChannel>(UseAbilityRequest {
                ability: AbilityId::Fireball,
                target_id: Some(dummy_id),
            });
    }
    step_pair(&mut server, &mut client, Duration::from_millis(200));

    // Strafe sideways while facing the Training Dummy during the cast — must NOT interrupt!
    client.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand {
        move_right: 1.0,
        yaw: face_yaw,
        ..Default::default()
    };
    step_pair(&mut server, &mut client, Duration::from_millis(600));
    client.world_mut().resource_mut::<TestDesiredInput>().0 = InputCommand {
        yaw: face_yaw,
        ..Default::default()
    };

    // Wait for remaining cast time + replication.
    step_pair(&mut server, &mut client, Duration::from_millis(1800));

    let dummy_hp_after = server_unit_hp(&mut server, dummy_id).unwrap();
    assert_eq!(
        dummy_hp_before - dummy_hp_after,
        AbilityId::Fireball.spec().amount,
        "Fireball cast while moving must complete and deal exact authoritative damage"
    );

    let hit_event_seen = client
        .world()
        .resource::<TestCombatInbox>()
        .events
        .iter()
        .any(|e| {
            matches!(
                e.kind,
                CombatEventKind::AbilityHit {
                    target,
                    ability: AbilityId::Fireball,
                    amount,
                    is_heal: false,
                    ..
                } if target == dummy_id && amount == AbilityId::Fireball.spec().amount
            )
        });
    assert!(
        hit_event_seen,
        "client should receive authoritative CombatEventKind::AbilityHit for Fireball"
    );
}

fn server_unit_hp(server: &mut App, entity_id: EntityId) -> Option<u32> {
    let world = server.world_mut();
    let mut q = world.query::<(&NetEntityId, &CombatVitals)>();
    q.iter(world)
        .find(|(id, _)| id.0 == entity_id)
        .map(|(_, v)| v.hp)
}
