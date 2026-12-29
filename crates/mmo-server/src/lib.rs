pub mod character_state;
pub mod combat;
pub mod npcs;

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use bevy::prelude::*;
use bevy::state::app::StatesPlugin;
use lightyear::prelude::input::native::ActionState;
use lightyear::prelude::server::*;
use lightyear::prelude::*;
use mmo_protocol::{
    CastState, CharacterId, CharacterState, ClientHello, CombatCooldowns, CombatVitals,
    ControlChannel, DEFAULT_SERVER_PORT, DEFAULT_TICK_RATE_HZ, EntityId, Faction, InputCommand,
    MmoProtocolPlugin, NETCODE_CLIENT_TIMEOUT_SECS, NetEntityId, PROTOCOL_ID, PROTOCOL_VERSION,
    PlayerAppearance, ServerWelcome, SessionId, Tick, UnitFaction, ZoneId, sim_tick_duration,
};
use mmo_sim::{
    DEFAULT_WORLD_SEED, MmoSimPlugin, PendingInput, SimPreSet, SimSet, SimTick,
    SimTickDrivenExternally, WorldTerrainConfig, ZoneManifest,
};

use crate::character_state::{
    ActiveCharacterIdentity, InMemoryCharacterRegistry, sync_active_character_snapshots,
};
use crate::combat::{CombatSet, ServerCombatPlugin, ServerCombatState};
use crate::npcs::{drive_npc_ai_movement, spawn_zone_npcs};

/// Wake-up interval for the headless server's main Bevy schedule (UDP I/O, pings, and messages).
///
/// Kept deliberately faster than `sim_tick_duration()` (30 Hz / 33.3 ms) so incoming packets and
/// ping/pong responses are serviced promptly without artificial sleep latency, while `FixedUpdate`
/// physics and `lightyear` replication remain strictly locked at 30 Hz.
pub const SERVER_IO_POLL_INTERVAL: Duration = Duration::from_millis(4);

/// Configuration for a headless MMO Zone Server instance.
#[derive(Resource, Debug, Clone)]
pub struct MmoServerConfig {
    pub zone_id: ZoneId,
    pub world_seed: u64,
    pub bind_addr: SocketAddr,
    /// Additional public/advertised server addresses accepted during Netcode connect-token
    /// validation when `bind_addr` differs from the address clients connect to (e.g. binding
    /// `0.0.0.0:5000` in WSL2, Docker, or cloud VMs while clients connect via the host/public IP).
    pub additional_expected_addresses: Vec<SocketAddr>,
    /// Netcode private signing key (configured via `MMO_NETCODE_KEY_HEX`; only falls back to
    /// `mmo_protocol::dev_auth::DEV_PRIVATE_KEY` when the `dev-auth` feature is enabled).
    pub private_key: [u8; 32],
    pub link_conditioner: Option<LinkConditionerConfig>,
}

impl MmoServerConfig {
    /// Builds a server config with an explicit 32-byte Netcode private key (usable in production
    /// builds compiled with `--no-default-features`, where `dev-auth` is excluded).
    #[must_use]
    pub fn with_private_key(private_key: [u8; 32]) -> Self {
        Self {
            zone_id: ZoneId::new(1),
            world_seed: DEFAULT_WORLD_SEED,
            bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, DEFAULT_SERVER_PORT)),
            additional_expected_addresses: Vec::new(),
            private_key,
            link_conditioner: None,
        }
    }
}

#[cfg(feature = "dev-auth")]
impl Default for MmoServerConfig {
    fn default() -> Self {
        Self::with_private_key(mmo_protocol::dev_auth::DEV_PRIVATE_KEY)
    }
}

/// Tracks the UDP socket address actually bound by the server (useful when binding to port 0).
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct ServerBoundAddr(pub Option<SocketAddr>);

/// Marker component for the server's `NetcodeServer` / `ServerUdpIo` entity.
#[derive(Component, Debug, Default)]
pub struct ZoneServerEndpoint;

/// Server-side counter allocating sequential `EntityId`s, `SessionId`s, and fallback `CharacterId`s.
#[derive(Resource, Debug)]
pub(crate) struct ServerIdAllocator {
    next_entity_id: u64,
    next_session_id: u64,
    next_character_id: u64,
}

impl Default for ServerIdAllocator {
    fn default() -> Self {
        Self {
            next_entity_id: 1000,
            next_session_id: 1,
            next_character_id: 100_000,
        }
    }
}

impl ServerIdAllocator {
    pub(crate) fn alloc_entity_id(&mut self) -> EntityId {
        let id = EntityId::new(self.next_entity_id);
        self.next_entity_id += 1;
        id
    }

    pub(crate) fn alloc_session_id(&mut self) -> SessionId {
        let id = SessionId::new(self.next_session_id);
        self.next_session_id += 1;
        id
    }

    pub(crate) fn alloc_character_id(&mut self) -> CharacterId {
        let id = CharacterId::new(self.next_character_id);
        self.next_character_id += 1;
        id
    }
}

/// Headless Zone Server plugin wiring `lightyear` server plugins, `MmoProtocolPlugin`, and `MmoSimPlugin`.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "dev-auth", derive(Default))]
pub struct MmoServerPlugin {
    pub config: MmoServerConfig,
}

impl Plugin for MmoServerPlugin {
    fn build(&self, app: &mut App) {
        let world_seed = self.config.world_seed;
        if !app.is_plugin_added::<StatesPlugin>() {
            app.add_plugins(StatesPlugin);
        }
        app.add_plugins(ServerPlugins {
            tick_duration: sim_tick_duration(),
        })
        .add_plugins(MmoProtocolPlugin)
        .add_plugins(MmoSimPlugin { world_seed })
        .add_plugins(ServerCombatPlugin)
        .insert_resource(SimTickDrivenExternally)
        .insert_resource(ReplicationMetadata::new(sim_tick_duration()))
        .insert_resource(self.config.clone())
        .init_resource::<ServerBoundAddr>()
        .init_resource::<ServerIdAllocator>()
        .init_resource::<InMemoryCharacterRegistry>()
        .add_systems(Startup, (spawn_server_endpoint, spawn_zone_npcs))
        .add_systems(Update, (record_bound_addr, handle_client_hellos))
        .add_systems(
            FixedPreUpdate,
            sync_sim_tick_from_local_timeline.in_set(SimPreSet::SyncTick),
        )
        .add_systems(
            FixedUpdate,
            (apply_network_inputs, drive_npc_ai_movement).in_set(SimSet::Input),
        )
        .add_systems(
            FixedUpdate,
            sync_active_character_snapshots
                .after(CombatSet::Lifecycle)
                .in_set(SimSet::PostStep),
        )
        .add_systems(PostUpdate, sync_active_character_snapshots)
        .add_observer(on_client_link_added)
        .add_observer(on_client_connected);
    }
}

fn spawn_server_endpoint(mut commands: Commands, config: Res<MmoServerConfig>) {
    let netcode_config = NetcodeConfig {
        protocol_id: PROTOCOL_ID,
        private_key: config.private_key,
        client_timeout_secs: NETCODE_CLIENT_TIMEOUT_SECS,
        additional_expected_addresses: config.additional_expected_addresses.clone(),
        ..default()
    };

    let server_entity = commands
        .spawn((
            ZoneServerEndpoint,
            NetcodeServer::new(netcode_config),
            LocalAddr(config.bind_addr),
            ServerUdpIo,
        ))
        .id();

    commands.trigger(Start {
        entity: server_entity,
    });
    tracing::info!(
        zone_id = %config.zone_id,
        bind_addr = %config.bind_addr,
        public_addrs = ?config.additional_expected_addresses,
        seed = config.world_seed,
        "starting headless zone server endpoint"
    );
}

fn record_bound_addr(
    mut bound: ResMut<ServerBoundAddr>,
    query: Query<&LocalAddr, (With<ZoneServerEndpoint>, With<Linked>)>,
) {
    if bound.0.is_none()
        && let Ok(addr) = query.single()
    {
        bound.0 = Some(addr.0);
    }
}

fn on_client_link_added(
    trigger: On<Add<LinkOf>>,
    mut commands: Commands,
    config: Res<MmoServerConfig>,
    mut links: Query<&mut Link>,
) {
    let link_entity = trigger.entity;
    commands.entity(link_entity).insert(ReplicationSender);

    if let Some(conditioner_cfg) = &config.link_conditioner
        && let Ok(mut link) = links.get_mut(link_entity)
    {
        link.recv.conditioner = Some(RecvLinkConditioner::new(conditioner_cfg.clone()));
    }
}

fn resolve_character_id_for_peer(
    peer_id: PeerId,
    allocator: &mut ServerIdAllocator,
) -> CharacterId {
    match peer_id {
        PeerId::Netcode(client_id) => CharacterId::new(client_id),
        _ => allocator.alloc_character_id(),
    }
}

#[allow(clippy::too_many_arguments)]
fn on_client_connected(
    trigger: On<Add<Connected>>,
    mut commands: Commands,
    config: Res<MmoServerConfig>,
    manifest: Res<ZoneManifest>,
    terrain: Res<WorldTerrainConfig>,
    mut allocator: ResMut<ServerIdAllocator>,
    mut registry: ResMut<InMemoryCharacterRegistry>,
    mut clients: Query<(&RemoteId, Option<&mut MessageSender<ServerWelcome>>), With<LinkOf>>,
) {
    let link_entity = trigger.entity;
    let Ok((remote_id, welcome_sender)) = clients.get_mut(link_entity) else {
        return;
    };

    let peer_id = remote_id.0;
    let entity_id = allocator.alloc_entity_id();
    let session_id = allocator.alloc_session_id();
    let character_id = resolve_character_id_for_peer(peer_id, &mut allocator);

    // Default spawn on the obstacle-free plaza ring (or TrimeshOnly spawn list) from ZoneManifest.
    let spawn =
        manifest.spawn_point_for_slot(session_id.raw().saturating_sub(1) as usize, &terrain);
    let default_state = CharacterState::standing_at(spawn.x, spawn.y, spawn.z, 0.0);
    let default_appearance = PlayerAppearance {
        display_name: format!("Player-{}", character_id.raw() % 1000),
        archetype: "player_capsule".to_string(),
        color_rgba: player_palette_color(character_id.raw()),
    };

    // Claim authoritative ownership keyed by stable CharacterId (bumping OwnershipEpoch).
    let snapshot = registry.claim_or_create(
        character_id,
        config.zone_id,
        default_state,
        default_appearance,
        CombatVitals::player_default(),
    );

    let initial_state = snapshot.to_character_state();
    let appearance = snapshot.to_appearance();
    let vitals = snapshot.to_vitals();

    let player_entity = commands
        .spawn((
            (
                NetEntityId(entity_id),
                ActiveCharacterIdentity {
                    character_id: snapshot.character_id,
                    zone_id: snapshot.zone_id,
                    ownership_epoch: snapshot.ownership_epoch,
                },
                appearance,
                initial_state,
                PendingInput::default(),
                ActionState::<InputCommand>::default(),
                Transform::from_translation(initial_state.position)
                    .with_rotation(Quat::from_rotation_y(initial_state.yaw)),
            ),
            (
                UnitFaction(Faction::Player),
                vitals,
                CastState::default(),
                CombatCooldowns::default(),
                ServerCombatState::new(default_state.position, default_state.yaw),
            ),
            (
                Replicate::to_clients(NetworkTarget::All),
                PredictionTarget::to_clients(NetworkTarget::Single(peer_id)),
                InterpolationTarget::to_clients(NetworkTarget::AllExceptSingle(peer_id)),
                ControlledBy {
                    owner: link_entity,
                    lifetime: Lifetime::SessionBased,
                },
            ),
        ))
        .id();

    if let Some(mut sender) = welcome_sender {
        sender.send::<ControlChannel>(ServerWelcome {
            protocol_version: PROTOCOL_VERSION,
            session_id,
            character_id: snapshot.character_id,
            ownership_epoch: snapshot.ownership_epoch,
            zone_id: snapshot.zone_id,
            player_entity_id: entity_id,
            tick_rate_hz: DEFAULT_TICK_RATE_HZ,
            world_seed: config.world_seed,
        });
    }

    tracing::info!(
        %session_id,
        character_id = %snapshot.character_id,
        ownership_epoch = %snapshot.ownership_epoch,
        zone_id = %snapshot.zone_id,
        %entity_id,
        ?peer_id,
        ?player_entity,
        "client connected; spawned authoritative player"
    );
}

fn handle_client_hellos(
    mut receivers: Query<(Entity, &RemoteId, &mut MessageReceiver<ClientHello>), With<LinkOf>>,
    mut players: Query<(&ControlledBy, &mut PlayerAppearance)>,
) {
    for (link_entity, remote_id, mut receiver) in &mut receivers {
        for hello in receiver.receive() {
            tracing::info!(
                peer_id = ?remote_id.0,
                protocol_version = hello.protocol_version,
                display_name = %hello.display_name,
                "received ClientHello"
            );
            if !hello.display_name.trim().is_empty() {
                for (controlled_by, mut appearance) in &mut players {
                    if controlled_by.owner == link_entity {
                        appearance.display_name.clone_from(&hello.display_name);
                    }
                }
            }
        }
    }
}

/// Synchronizes `mmo-sim`'s `SimTick` to `lightyear`'s authoritative `LocalTimeline` tick at the
/// start of every fixed step so deterministic transports match clients tick-for-tick (ADR-021).
fn sync_sim_tick_from_local_timeline(timeline: Res<LocalTimeline>, mut sim_tick: ResMut<SimTick>) {
    sim_tick.0 = Tick::new(u64::from(timeline.tick().0));
}

/// Copies the latest `lightyear` client `ActionState<InputCommand>` into `mmo-sim`'s `PendingInput`
/// inside `SimSet::Input` right before `SimSet::Step` runs `step_character`.
/// Dead players have movement input neutralized so corpses stay stationary until respawn.
fn apply_network_inputs(
    mut query: Query<(
        &ActionState<InputCommand>,
        &mut PendingInput,
        Option<&CombatVitals>,
    )>,
) {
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

fn player_palette_color(index: u64) -> [f32; 4] {
    const PALETTE: [[f32; 4]; 6] = [
        [0.20, 0.55, 0.95, 1.0],
        [0.92, 0.35, 0.28, 1.0],
        [0.25, 0.80, 0.45, 1.0],
        [0.95, 0.75, 0.20, 1.0],
        [0.72, 0.35, 0.90, 1.0],
        [0.20, 0.80, 0.85, 1.0],
    ];
    PALETTE[(index as usize) % PALETTE.len()]
}
