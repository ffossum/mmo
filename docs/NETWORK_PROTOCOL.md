# Network Protocol & Replication Specification (`lightyear 0.31`)

## 1. Transport Stack

- **Real-Time Client ↔ Zone Traffic (Decided):** **[`lightyear` `0.31`](https://crates.io/crates/lightyear)** running **Netcode (`lightyear_netcode`) over native UDP (`lightyear_udp`)**.
  - Provides `chacha20poly1305` packet encryption, signed `ConnectToken` session authentication (which maps cleanly to Auth Service login and Zone Handoff tokens), zero head-of-line blocking, reliable ordered channels alongside unreliable sequenced state updates, binary delta compression, packet fragmentation, client-side prediction/rollback, and remote entity interpolation.
  - Development builds use an explicitly dev-gated private key (`dev_auth`); production deployments issue per-session signed `ConnectToken`s from the Auth/Coordinator service so private keys never touch client binaries.
- **Out-of-Band Client ↔ Backend Traffic (Deferred):** Auth/Login, Character Select, Social/Chat, Mail, and Auction House do **not** run over the 30 Hz zone UDP loop. The out-of-band wire protocol will be chosen when those services are designed (candidate options include **HTTPS/JSON**, **gRPC**, or **WebSockets** for persistent chat/presence streams).
- **Debugging & Network Simulation:** Inspect live state via `tracing` structured logs, `lightyear` metrics, and the client `F3`/`F4` debug HUD; inject latency, jitter, and packet loss in tests via `lightyear`'s built-in `LinkConditioner`.

---

## 2. Shared Protocol Crate (`mmo-protocol`)

`mmo-protocol` defines the contract compiled into both `mmo-server` and `mmo-client`, with `client` and `server` pass-through features (`lightyear/client`, `lightyear/server`) keeping production `mmo-server` server-only (ADR-014).

### Core Domain IDs
- `EntityId(u64)`, `ZoneId(u32)`, `SessionId(u64)`, `CharacterId(u64)`, `OwnershipEpoch(u64)`, `Tick(u64)`.

### Replicated Components & Prediction/Interpolation Modes
Registered identically on server and client via `MmoProtocolPlugin`:

| Component | Replication Mode (Local Player) | Replication Mode (Remote Units) | Purpose |
| :--- | :--- | :--- | :--- |
| `NetEntityId` | Confirmed (immutable) | Confirmed (immutable) | Stable network identity across logs, UI, and zone handoffs |
| `PlayerAppearance` | Confirmed (immutable) | Confirmed (immutable) | Display name, geometric archetype, RGBA color |
| `UnitFaction` | Confirmed | Confirmed | Faction alignment (`Player`, `HostileNpc`, `TrainingDummy`) |
| `CombatVitals` | Confirmed | Confirmed | Authoritative HP, Mana, alive, and in-combat status |
| `CastState` | Confirmed | Confirmed | Active clock-independent cast progress & live aim |
| `EnemyTelegraph` | Confirmed | Confirmed | Active enemy wind-up telegraph (`Cone` / `Circle`) |
| `CombatCooldowns` | Confirmed | Confirmed | Authoritative GCD & per-ability cooldown ticks |
| `ProjectileState` | **`Interpolated`** | **`Interpolated`** (`lerp_projectile_state`) | Server-authoritative flying 3D skillshot projectiles |
| `CharacterState` (`position`, `velocity`, `yaw`, `grounded`) | **`Predicted`** (tolerant rollback predicate + visual smoothing) | **`Interpolated`** (shortest-arc `lerp_character_state`) | Authoritative zone-local kinematic state stepped in `mmo-sim` |

### Client Inputs (`InputCommand`)
- Sampled at 30 Hz `FixedUpdate` and streamed redundantly by `lightyear_inputs_native`:
  - `move_forward: f32`, `move_right: f32`, `yaw: f32`, `jump: bool`.
- Server always sanitizes incoming inputs (`InputCommand::sanitized`) before stepping `mmo-sim`.

### Channels & Control/Combat Messages
- **`ControlChannel` (Reliable, Ordered, Bidirectional):**
  - `ClientHello { protocol_version, display_name }`
  - `ServerWelcome { protocol_version, session_id, zone_id, player_entity_id, tick_rate_hz, world_seed }`
  - Future reliable control messages (e.g., `ZoneHandoff` with signed `ConnectToken` + target zone address).
- **`CombatChannel` (Reliable, Ordered, Bidirectional):**
  - Client → Server: `UseAbilityRequest { ability, aim }`, `UpdateCastAimRequest { aim }`, `CancelCastRequest`.
  - Server → Client: `ActionError { reason }` (requesting client only) and `CombatEvent { tick, kind }` (authoritative hits, cleaves, AoE bursts, projectile impacts, deaths, respawns).
  - **Invariants:** Because `lightyear 0.31` attaches each `MessageReceiver<M>` lazily on first arrival and clears buffers in `Last`, receivers are always queried individually per message type and drained every `Update` frame into a server-side fixed-tick command queue.
- **Replication & Input Channels:** Managed internally by `lightyear` / `bevy_replicon`.

---

## 3. Tick Synchronization & Server Scheduling

- **Fixed Simulation & Replication Rate:** **`30 Hz`** (`sim_tick_duration() = 1/30 s`) on both server and client `FixedUpdate`, advertised explicitly via `ReplicationMetadata::new(sim_tick_duration())`.
- **Decoupled Headless Server I/O Loop:** `mmo-server` wakes its Bevy `Main` schedule at `SERVER_IO_POLL_INTERVAL` (`4 ms`) to service non-blocking UDP sockets and `Ping`/`Pong` promptly without artificial sleep latency, while `FixedUpdate` physics and `lightyear` replication remain strictly locked at `30 Hz`.
- **Change-Driven Idle Bandwidth Suppression:** `mmo-sim` updates `CharacterState` via `set_if_neq`, so grounded stationary players trigger zero `Changed<CharacterState>` events and emit zero replication mutation traffic.

---

## 4. Spatial Interest Management (AOI) — Phase 8+

Because realms have **no zone layering** (ADR-011), Phase 8 introduces spatial Area-of-Interest (AOI) culling aligned with **`lightyear 0.31` / `bevy_replicon 0.45`'s native capabilities** across players, NPCs, loot, combat events, and moving transports:

- **Primary Mechanism (`ClientVisibility` + Spatial Index):** Maintain a spatial index on the server and toggle per-client entity visibility via `bevy_replicon`'s `ClientVisibility` with enter/exit hysteresis so clients only receive nearby entities (plus a prioritized cap on maximum visible players in extreme crowds, always keeping party/guild/targets visible).
- **Idle Suppression First:** Combined with `set_if_neq` idle suppression, stationary capital-city crowds already generate near-zero ongoing mutation bandwidth.
- **Measured Optimization:** Exact cell dimensions, visibility radii, and whether additional per-tier update throttling is needed will be investigated and validated against `lightyear 0.31`'s APIs and the 100+ bot benchmark during Phase 8 rather than over-specified upfront.

---

## 5. Multi-Zone Handoff & Border Ghosts (Phase 9+)

Option 3 Distributed Zones layer cleanly over `lightyear` Netcode/UDP via two mechanisms outside `lightyear`:

1. **Border Ghost Sync (Zone ↔ Zone via Real-Time Broker):**
   - Zones publish lightweight transform updates for entities inside their non-combat border overlap band over the realm's real-time broker (candidate options: **Valkey** or **NATS**).
   - The adjacent Zone Server spawns read-only ghost entities (`Interpolated` only) into its `lightyear` world so players approaching a zone line see neighbors across the border seamlessly.
2. **Signed `ConnectToken` Handoff (Non-Combat Border Corridor + Hysteresis):**
   - Crossing the border past the hysteresis buffer triggers an `OwnershipEpoch`-fenced entity state transfer from Zone A → Zone B.
   - Zone A sends a reliable `ZoneHandoff` control message containing Zone B's address and a short-lived signed Netcode `ConnectToken`; the client switches its `lightyear` connection cleanly to Zone B with zero combat disruption.
