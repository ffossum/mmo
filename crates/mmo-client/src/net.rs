use std::net::{Ipv4Addr, SocketAddr};

use bevy::prelude::*;
use lightyear::prelude::client::input::InputSystems;
use lightyear::prelude::client::*;
use lightyear::prelude::input::native::{ActionState, InputMarker};
use lightyear::prelude::*;
use mmo_protocol::{
    CharacterState, ClientHello, ControlChannel, DEFAULT_SERVER_PORT, DEV_PRIVATE_KEY,
    InputCommand, MmoProtocolPlugin, PROTOCOL_ID, PROTOCOL_VERSION, ServerWelcome,
    sim_tick_duration,
};
use mmo_sim::{DEFAULT_WORLD_SEED, MmoSimPlugin, PendingInput, SimSet};

/// Configuration for the client's `lightyear` connection.
#[derive(Resource, Debug, Clone)]
pub struct ClientNetConfig {
    pub server_addr: SocketAddr,
    pub client_id: u64,
    pub display_name: String,
    pub world_seed: u64,
    pub link_conditioner: Option<LinkConditionerConfig>,
}

impl Default for ClientNetConfig {
    fn default() -> Self {
        Self {
            server_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, DEFAULT_SERVER_PORT)),
            client_id: 1,
            display_name: "Adventurer".to_string(),
            world_seed: DEFAULT_WORLD_SEED,
            link_conditioner: None,
        }
    }
}

/// Desired movement input for the local predicted player (written by keyboard/camera or tests).
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct DesiredInput(pub InputCommand);

/// Tracks the client's local `Predicted` player entity once spawned by replication.
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct LocalPlayerEntity(pub Option<Entity>);

/// Stores the latest `ServerWelcome` received on `ControlChannel`.
#[derive(Resource, Debug, Default, Clone)]
pub struct ReceivedWelcome(pub Option<ServerWelcome>);

/// Marker component for the client's `NetcodeClient` / `UdpIo` connection entity.
#[derive(Component, Debug, Default)]
pub struct ClientConnectionEntity;

/// Headless-safe client networking plugin wiring `lightyear` `ClientPlugins`, `MmoProtocolPlugin`,
/// and `MmoSimPlugin` for CSP, rollback reconciliation, and remote interpolation.
#[derive(Debug, Default, Clone)]
pub struct MmoClientNetPlugin {
    pub config: ClientNetConfig,
}

impl Plugin for MmoClientNetPlugin {
    fn build(&self, app: &mut App) {
        let world_seed = self.config.world_seed;
        app.add_plugins(ClientPlugins {
            tick_duration: sim_tick_duration(),
        })
        .add_plugins(MmoProtocolPlugin)
        .add_plugins(MmoSimPlugin { world_seed })
        .init_resource::<PredictionManager>()
        .insert_resource(self.config.clone())
        .init_resource::<DesiredInput>()
        .init_resource::<LocalPlayerEntity>()
        .init_resource::<ReceivedWelcome>()
        .add_systems(Startup, spawn_and_connect_client)
        .add_systems(
            FixedPreUpdate,
            write_local_client_input.in_set(InputSystems::WriteClientInputs),
        )
        .add_systems(FixedUpdate, apply_predicted_inputs.in_set(SimSet::Input))
        .add_systems(Update, receive_server_welcome)
        .add_systems(PostUpdate, sync_interpolated_transforms)
        .add_observer(on_client_connected)
        .add_observer(on_predicted_player_added)
        .add_observer(on_interpolated_player_added);
    }
}

fn spawn_and_connect_client(mut commands: Commands, config: Res<ClientNetConfig>) {
    let auth = Authentication::Manual {
        server_addr: config.server_addr,
        client_id: config.client_id,
        private_key: DEV_PRIVATE_KEY,
        protocol_id: PROTOCOL_ID,
    };

    let netcode_client =
        NetcodeClient::new(auth, NetcodeConfig::default()).expect("valid dev NetcodeClient");

    let mut link = Link::default();
    if let Some(cond_cfg) = &config.link_conditioner {
        link = link.with_conditioner(RecvLinkConditioner::new(cond_cfg.clone()));
    }

    let client_entity = commands
        .spawn((
            ClientConnectionEntity,
            netcode_client,
            LocalAddr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
            UdpIo::default(),
            link,
            ReplicationReceiver,
        ))
        .id();

    commands.trigger(Connect {
        entity: client_entity,
    });
}

fn on_client_connected(
    trigger: On<Add<Connected>>,
    config: Res<ClientNetConfig>,
    mut senders: Query<&mut MessageSender<ClientHello>, With<ClientConnectionEntity>>,
) {
    if let Ok(mut sender) = senders.get_mut(trigger.entity) {
        sender.send::<ControlChannel>(ClientHello {
            protocol_version: PROTOCOL_VERSION,
            display_name: config.display_name.clone(),
        });
    }
}

fn receive_server_welcome(
    mut welcome: ResMut<ReceivedWelcome>,
    mut receivers: Query<&mut MessageReceiver<ServerWelcome>, With<ClientConnectionEntity>>,
) {
    for mut receiver in &mut receivers {
        for msg in receiver.receive() {
            welcome.0 = Some(msg);
        }
    }
}

fn on_predicted_player_added(
    trigger: On<Add<Predicted>>,
    mut commands: Commands,
    mut local_player: ResMut<LocalPlayerEntity>,
    query: Query<&CharacterState, With<Controlled>>,
) {
    let entity = trigger.entity;
    let Ok(state) = query.get(entity) else {
        return;
    };

    local_player.0 = Some(entity);
    commands.entity(entity).insert((
        InputMarker::<InputCommand>::default(),
        ActionState::<InputCommand>::default(),
        PendingInput::default(),
        Transform::from_translation(state.position).with_rotation(Quat::from_rotation_y(state.yaw)),
    ));
}

fn on_interpolated_player_added(
    trigger: On<Add<Interpolated>>,
    mut commands: Commands,
    query: Query<&CharacterState>,
) {
    let entity = trigger.entity;
    let Ok(state) = query.get(entity) else {
        return;
    };

    // Remote interpolated entities NEVER receive `PendingInput` (ADR-013),
    // so `SimSet::Step` skips them while `lightyear` interpolates `CharacterState`.
    commands.entity(entity).insert(
        Transform::from_translation(state.position).with_rotation(Quat::from_rotation_y(state.yaw)),
    );
}

fn write_local_client_input(
    desired: Res<DesiredInput>,
    mut query: Query<&mut ActionState<InputCommand>, With<InputMarker<InputCommand>>>,
) {
    for mut action_state in &mut query {
        action_state.0 = desired.0;
    }
}

/// Copies `ActionState<InputCommand>` (populated by `lightyear` both during live ticks and
/// rollbacks) into `PendingInput` on `Predicted` entities before `SimSet::Step`.
fn apply_predicted_inputs(
    mut query: Query<(&ActionState<InputCommand>, &mut PendingInput), With<Predicted>>,
) {
    for (action_state, mut pending_input) in &mut query {
        pending_input.0 = action_state.0;
    }
}

fn sync_interpolated_transforms(
    mut query: Query<(&CharacterState, &mut Transform), With<Interpolated>>,
) {
    for (state, mut transform) in &mut query {
        transform.translation = state.position;
        transform.rotation = Quat::from_rotation_y(state.yaw);
    }
}
