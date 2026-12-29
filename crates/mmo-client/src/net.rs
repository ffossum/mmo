use std::collections::VecDeque;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use bevy::prelude::*;
use lightyear::prelude::client::input::InputSystems;
use lightyear::prelude::client::*;
use lightyear::prelude::input::native::{ActionState, InputMarker};
use lightyear::prelude::*;
use mmo_protocol::{
    ActionError, ActionErrorKind, CancelCastRequest, CharacterState, ClientHello, CombatChannel,
    CombatEvent, CombatVitals, ControlChannel, DEFAULT_SERVER_PORT, InputCommand,
    MmoProtocolPlugin, NETCODE_CLIENT_TIMEOUT_SECS, NETCODE_TOKEN_EXPIRE_SECS, PROTOCOL_ID,
    PROTOCOL_VERSION, ServerWelcome, Tick, UpdateCastAimRequest, UseAbilityRequest,
    sim_tick_duration,
};
use mmo_sim::{
    DEFAULT_WORLD_SEED, MmoSimPlugin, PendingInput, SimPreSet, SimSet, SimTick,
    SimTickDrivenExternally,
};

/// Wait a few rendered frames before opening the Netcode handshake so initial GPU shader/pipeline
/// compilation does not stall keepalives during the first connect attempt.
const INITIAL_CONNECT_DELAY_FRAMES: u8 = 6;

/// Configuration for the client's `lightyear` connection.
#[derive(Resource, Debug, Clone)]
pub struct ClientNetConfig {
    pub server_addr: SocketAddr,
    pub client_id: u64,
    pub display_name: String,
    pub world_seed: u64,
    /// Netcode private key (configured via `MMO_NETCODE_KEY_HEX` or auth token in production;
    /// falls back to `mmo_protocol::dev_auth::DEV_PRIVATE_KEY` only with `dev-auth` enabled).
    pub private_key: [u8; 32],
    pub link_conditioner: Option<LinkConditionerConfig>,
}

impl ClientNetConfig {
    #[must_use]
    pub fn with_private_key(private_key: [u8; 32]) -> Self {
        Self {
            server_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, DEFAULT_SERVER_PORT)),
            client_id: 1,
            display_name: "Adventurer".to_string(),
            world_seed: DEFAULT_WORLD_SEED,
            private_key,
            link_conditioner: None,
        }
    }
}

#[cfg(feature = "dev-auth")]
impl Default for ClientNetConfig {
    fn default() -> Self {
        Self::with_private_key(mmo_protocol::dev_auth::DEV_PRIVATE_KEY)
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

/// System set for client combat input systems that enqueue requests into `ClientCombatOutbox`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CombatInputSet;

/// Headless-safe outbound queue for client aimed combat requests flushed over `CombatChannel`.
#[derive(Resource, Debug, Default)]
pub struct ClientCombatOutbox {
    pub ability_requests: Vec<UseAbilityRequest>,
    pub cast_aim_update: Option<UpdateCastAimRequest>,
    pub cancel_cast: bool,
}

impl ClientCombatOutbox {
    pub fn clear(&mut self) {
        self.ability_requests.clear();
        self.cast_aim_update = None;
        self.cancel_cast = false;
    }
}

/// Headless-safe Bevy `Message` emitted for every authoritative `CombatEvent` received from the
/// server so VFX, floating combat numbers, and logs consume events reliably regardless of `Update`
/// system ordering.
#[derive(Message, Debug, Clone, Copy)]
pub struct IncomingCombatEvent(pub CombatEvent);

/// Headless-safe inbound feed of rolling combat history and latest action error from the server.
#[derive(Resource, Debug, Default)]
pub struct ClientCombatFeed {
    /// Bounded rolling history of recent combat events.
    pub history: VecDeque<CombatEvent>,
    /// Latest server action error and remaining display time (seconds).
    pub last_error: Option<(ActionErrorKind, f32)>,
}

impl ClientCombatFeed {
    pub fn clear(&mut self) {
        self.history.clear();
        self.last_error = None;
    }
}

/// Defers the initial connection handshake until the first few render frames complete.
#[derive(Resource, Debug)]
struct PendingInitialConnect {
    frames_remaining: u8,
    triggered: bool,
}

impl Default for PendingInitialConnect {
    fn default() -> Self {
        Self {
            frames_remaining: INITIAL_CONNECT_DELAY_FRAMES,
            triggered: false,
        }
    }
}

/// Marker component for the client's `NetcodeClient` / `UdpIo` connection entity.
#[derive(Component, Debug, Default)]
pub struct ClientConnectionEntity;

/// Headless-safe client networking plugin wiring `lightyear` `ClientPlugins`, `MmoProtocolPlugin`,
/// and `MmoSimPlugin` for CSP, rollback reconciliation, and remote interpolation.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "dev-auth", derive(Default))]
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
        .insert_resource(SimTickDrivenExternally)
        .init_resource::<PredictionManager>()
        .insert_resource(self.config.clone())
        .init_resource::<DesiredInput>()
        .init_resource::<LocalPlayerEntity>()
        .init_resource::<ReceivedWelcome>()
        .init_resource::<PendingInitialConnect>()
        .init_resource::<ClientCombatOutbox>()
        .init_resource::<ClientCombatFeed>()
        .add_message::<IncomingCombatEvent>()
        .add_systems(
            FixedPreUpdate,
            (
                sync_sim_tick_from_local_timeline.in_set(SimPreSet::SyncTick),
                write_local_client_input.in_set(InputSystems::WriteClientInputs),
            ),
        )
        .add_systems(FixedUpdate, apply_predicted_inputs.in_set(SimSet::Input))
        .add_systems(
            Update,
            (
                deferred_initial_connect,
                handle_manual_reconnect,
                receive_server_welcome,
                receive_combat_messages,
                flush_combat_requests.after(CombatInputSet),
            ),
        )
        .add_systems(PostUpdate, sync_interpolated_transforms)
        .add_observer(on_client_connected)
        .add_observer(on_client_disconnected)
        .add_observer(on_predicted_player_added)
        .add_observer(on_interpolated_player_added);
    }
}

fn spawn_client_connection(commands: &mut Commands, config: &ClientNetConfig) -> Entity {
    let auth = Authentication::Manual {
        server_addr: config.server_addr,
        client_id: config.client_id,
        private_key: config.private_key,
        protocol_id: PROTOCOL_ID,
    };

    let netcode_config = NetcodeConfig {
        client_timeout_secs: NETCODE_CLIENT_TIMEOUT_SECS,
        token_expire_secs: NETCODE_TOKEN_EXPIRE_SECS,
        ..default()
    };

    let netcode_client = NetcodeClient::new(auth, netcode_config).expect("valid dev NetcodeClient");

    let mut link = Link::default();
    if let Some(cond_cfg) = &config.link_conditioner {
        link = link.with_conditioner(RecvLinkConditioner::new(cond_cfg.clone()));
    }

    let local_addr = match config.server_addr {
        SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
        SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
    };

    let client_entity = commands
        .spawn((
            ClientConnectionEntity,
            netcode_client,
            LocalAddr(local_addr),
            UdpIo::default(),
            link,
            ReplicationReceiver,
        ))
        .id();

    commands.trigger(Connect {
        entity: client_entity,
    });
    client_entity
}

fn deferred_initial_connect(
    mut commands: Commands,
    config: Res<ClientNetConfig>,
    mut pending: ResMut<PendingInitialConnect>,
) {
    if pending.triggered {
        return;
    }
    if pending.frames_remaining > 0 {
        pending.frames_remaining -= 1;
        return;
    }
    pending.triggered = true;
    spawn_client_connection(&mut commands, &config);
}

fn handle_manual_reconnect(
    mut commands: Commands,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    config: Res<ClientNetConfig>,
    disconnected: Query<Entity, (With<ClientConnectionEntity>, With<Disconnected>)>,
) {
    let Some(keys) = keys else {
        return;
    };
    if !keys.just_pressed(KeyCode::KeyR) {
        return;
    }
    if let Ok(old_entity) = disconnected.single() {
        commands.entity(old_entity).despawn();
        spawn_client_connection(&mut commands, &config);
    }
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

fn on_client_disconnected(
    _trigger: On<Add<Disconnected>>,
    mut local_player: ResMut<LocalPlayerEntity>,
    mut welcome: ResMut<ReceivedWelcome>,
    mut outbox: ResMut<ClientCombatOutbox>,
    mut feed: ResMut<ClientCombatFeed>,
) {
    local_player.0 = None;
    welcome.0 = None;
    outbox.clear();
    feed.clear();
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

fn receive_combat_messages(
    time: Res<Time>,
    mut feed: ResMut<ClientCombatFeed>,
    mut ev_writer: MessageWriter<IncomingCombatEvent>,
    mut event_rxs: Query<&mut MessageReceiver<CombatEvent>, With<ClientConnectionEntity>>,
    mut error_rxs: Query<&mut MessageReceiver<ActionError>, With<ClientConnectionEntity>>,
) {
    if let Some((_, ref mut ttl)) = feed.last_error {
        *ttl -= time.delta_secs();
        if *ttl <= 0.0 {
            feed.last_error = None;
        }
    }

    for mut event_rx in &mut event_rxs {
        for ev in event_rx.receive() {
            ev_writer.write(IncomingCombatEvent(ev));
            feed.history.push_back(ev);
            while feed.history.len() > 32 {
                feed.history.pop_front();
            }
        }
    }
    for mut error_rx in &mut error_rxs {
        for err in error_rx.receive() {
            feed.last_error = Some((err.reason, 2.2));
        }
    }
}

type ClientCombatSenders<'a> = (
    &'a mut MessageSender<UseAbilityRequest>,
    &'a mut MessageSender<UpdateCastAimRequest>,
    &'a mut MessageSender<CancelCastRequest>,
);

fn flush_combat_requests(
    mut outbox: ResMut<ClientCombatOutbox>,
    mut senders: Query<ClientCombatSenders<'_>, (With<ClientConnectionEntity>, With<Connected>)>,
) {
    let Ok((mut ability_tx, mut aim_tx, mut cancel_tx)) = senders.single_mut() else {
        return;
    };

    if outbox.cancel_cast {
        cancel_tx.send::<CombatChannel>(CancelCastRequest);
        outbox.cancel_cast = false;
    }
    if let Some(aim) = outbox.cast_aim_update.take() {
        aim_tx.send::<CombatChannel>(aim);
    }
    for req in outbox.ability_requests.drain(..) {
        ability_tx.send::<CombatChannel>(req);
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

/// Synchronizes `mmo-sim`'s `SimTick` to `lightyear`'s `LocalTimeline` during both live fixed
/// steps AND rollback replays so kinematic transport colliders match the server tick-for-tick.
fn sync_sim_tick_from_local_timeline(timeline: Res<LocalTimeline>, mut sim_tick: ResMut<SimTick>) {
    sim_tick.0 = Tick::new(u64::from(timeline.tick().0));
}

fn write_local_client_input(
    desired: Res<DesiredInput>,
    mut query: Query<&mut ActionState<InputCommand>, With<InputMarker<InputCommand>>>,
) {
    for mut action_state in &mut query {
        action_state.0 = desired.0;
    }
}

type PredictedInputItem<'a> = (
    &'a ActionState<InputCommand>,
    &'a mut PendingInput,
    Option<&'a CombatVitals>,
);

/// Copies `ActionState<InputCommand>` (populated by `lightyear` both during live ticks and
/// rollbacks) into `PendingInput` on `Predicted` entities before `SimSet::Step`.
fn apply_predicted_inputs(mut query: Query<PredictedInputItem<'_>, With<Predicted>>) {
    for (action_state, mut pending_input, vitals) in &mut query {
        if vitals.is_some_and(|v| !v.alive) {
            pending_input.0 = InputCommand {
                yaw: action_state.0.yaw,
                ..Default::default()
            };
        } else {
            pending_input.0 = action_state.0;
        }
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
