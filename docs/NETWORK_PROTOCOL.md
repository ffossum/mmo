# Network Protocol & Replication Specification

## 1. Transport Layer (`mmo-net` over QUIC / `quinn`)

Client–server networking runs over **QUIC** via the [`quinn`](https://crates.io/crates/quinn) crate. QUIC provides native TLS 1.3 encryption, connection migration resilience, multiplexed reliable streams, and **unreliable datagrams (RFC 9221)**—eliminating TCP head-of-line blocking for real-time movement while keeping reliable control messages ordered and safe.

### Channel Layout per Client Connection

| Channel | QUIC Primitive | Delivery Guarantee | Used For |
| :--- | :--- | :--- | :--- |
| **Control Stream** | Single bidirectional reliable stream (length-prefixed frames) | Reliable, ordered | Handshake (`ClientHello` / `ServerWelcome`), auth, entity spawn/despawn metadata, zone transfers, chat, reliable gameplay events |
| **Input Datagrams** | Client → Server unreliable datagrams | Unreliable, unordered | High-frequency `InputFrame` bundles (current + recent redundant inputs for loss resilience) |
| **Snapshot Datagrams** | Server → Client unreliable datagrams | Unreliable, unordered | Authoritative `WorldSnapshot` updates at server broadcast rate (e.g., 20–30 Hz), superseded immediately by newer ticks |

### Framing
- **Reliable Control Stream:** 4-byte big-endian `u32` payload length prefix (max frame cap enforced, e.g., 64 KiB) followed by encoded payload bytes.
- **Unreliable Datagrams:** Single self-contained encoded packet per datagram, kept under conservative MTU payload budget (`<= 1200` bytes) to avoid IP fragmentation.

### Async-to-Bevy Bridge
`quinn` runs on a dedicated `tokio` runtime thread pool inside `mmo-net`, decoupled from Bevy's synchronous ECS tick loop via bounded lock-free/async channels (`crossbeam-channel` or `tokio::sync::mpsc`):
- **Inbound:** Network tasks decode raw bytes via `Codec` and push typed `NetEvent`s into a bounded channel drained at the start of Bevy's `FixedPreUpdate` / `PreUpdate`.
- **Outbound:** Bevy systems enqueue typed messages into outbound channels flushed asynchronously by `mmo-net` tasks—network I/O **never** blocks the simulation tick.

---

## 2. Swappable Wire Codec (`Codec` Trait)

To prioritize inspectability and rapid debugging in the PoC while enabling effortless optimization later, serialization is isolated behind a `Codec` trait in `mmo-protocol`:

```rust
pub trait Codec: Send + Sync + 'static {
    fn encode<T: Serialize>(&self, msg: &T) -> Result<Vec<u8>, CodecError>;
    fn decode<T: DeserializeOwned>(&self, bytes: &[u8]) -> Result<T, CodecError>;
    fn format_id(&self) -> &'static str; // e.g. "json-v1", "bin-v1"
}
```

- **PoC Implementation (`JsonCodec`):** Uses `serde_json` UTF-8 JSON payloads with externally/internally tagged enums (`#[serde(tag = "type")]`). Any message can be logged verbatim in dev builds or inspected directly on the wire.
- **Future Production Implementation (`BinaryCodec`):** Swaps `JsonCodec` for compact binary encoding (e.g., `postcard` or custom bit-packed delta frames with quantized positions/rotations) negotiated via `ClientHello.protocol_format`. Neither `mmo-sim` nor gameplay systems need changes.

---

## 3. PoC Message Schemas (JSON v1)

All PoC messages include a `type` discriminator tag.

### Reliable Control Messages (Client → Server)

```json
{
  "type": "ClientHello",
  "protocol_version": 1,
  "codec": "json-v1",
  "display_name": "Arthas"
}
```

```json
{
  "type": "ClientGoodbye",
  "reason": "user_quit"
}
```

### Reliable Control Messages (Server → Client)

```json
{
  "type": "ServerWelcome",
  "protocol_version": 1,
  "session_id": 42,
  "zone_id": 1,
  "player_entity_id": 1001,
  "server_tick": 8420,
  "tick_rate_hz": 30,
  "world_seed": 1337
}
```

```json
{
  "type": "EntitySpawn",
  "entity_id": 1002,
  "zone_id": 1,
  "archetype": "player_capsule",
  "display_name": "Jaina",
  "color_rgba": [0.2, 0.5, 0.9, 1.0],
  "position": [12.5, 1.0, -4.0],
  "yaw": 1.57
}
```

```json
{
  "type": "EntityDespawn",
  "entity_id": 1002,
  "reason": "left_aoi"
}
```

### Unreliable Datagrams (Client → Server: Input Bundle)

Each datagram carries the newest `InputCommand` plus the last `K` (e.g., 2–3) redundant commands so single-packet UDP drops rarely cause missing server inputs.

```json
{
  "type": "InputBundle",
  "client_tick": 910,
  "commands": [
    {
      "seq": 909,
      "move_forward": 1.0,
      "move_right": 0.0,
      "yaw": 0.785,
      "jump": false
    },
    {
      "seq": 910,
      "move_forward": 1.0,
      "move_right": 0.0,
      "yaw": 0.802,
      "jump": true
    }
  ]
}
```

### Unreliable Datagrams (Server → Client: Authoritative Snapshot)

```json
{
  "type": "WorldSnapshot",
  "server_tick": 8451,
  "zone_id": 1,
  "last_processed_input_seq": 909,
  "entities": [
    {
      "entity_id": 1001,
      "position": [10.42, 1.05, -2.18],
      "velocity": [4.95, 0.0, 0.12],
      "yaw": 0.785,
      "grounded": true
    },
    {
      "entity_id": 1002,
      "position": [12.50, 1.00, -4.00],
      "velocity": [0.0, 0.0, 0.0],
      "yaw": 1.57,
      "grounded": true
    }
  ]
}
```

> **Note on Datagram Size in PoC:** Because JSON is verbose, each `EntityState` is ~120 bytes. A single 1200-byte datagram fits ~8 entities cleanly. If a client's Area of Interest (AOI) contains more entities than fit in one datagram, the server fragments the tick's snapshot into multiple self-contained `WorldSnapshot` datagrams (each valid independently, ordered by `server_tick`), or prioritizes the closest/moving entities first. Switching to binary encoding in Phase 7 increases capacity by ~5–8x per datagram.

---

## 4. Tick Synchronization & Input Buffering

- **Fixed Simulation Rate:** Both server and client simulation run at **`30 Hz`** (`dt = 1/30 s ≈ 33.33 ms`) in Bevy's `FixedUpdate` schedule.
- **Server Input Queue:** The server maintains a small per-player jitter buffer (1–2 ticks) of incoming `InputCommand`s keyed by `seq`. On each fixed tick:
  - Consume the next expected `seq` (clamped inputs: movement vector length `<= 1.0`, valid finite floats).
  - If an input is missing due to packet loss, repeat the last neutral/held input (without re-triggering edge-triggered `jump`) up to a small cap so the player doesn't freeze momentarily.
  - Record `last_processed_input_seq` in the outgoing `WorldSnapshot` so the client knows exactly which predicted inputs have been confirmed.
- **Client Tick Pacing:** The client tracks the lead between its local input sequence and server acknowledgments, applying subtle speed nudges (±1–2% time dilation or occasional ±1 tick adjustment) if clock drift pushes inputs too late (buffer underrun) or too early (excessive buffer latency).

---

## 5. Spatial Interest Management (AOI) — Phase 5+

In an MMO, naive $O(N^2)$ full-world broadcast does not scale. Starting in Phase 5, every Zone Server maintains a **2D Uniform Spatial Grid** over $(X, Z)$:

- **Cell Size:** `32m × 32m` (configurable per zone).
- **Visibility Radius:** Default `96m` (3-cell Chebyshev neighborhood around the player's cell) with a small despawn hysteresis (`112m`) to avoid rapid spawn/despawn churn on cell boundaries.
- **Enter / Leave Events:** Crossing cell boundaries computes the delta set of visible entities and emits reliable `EntitySpawn` / `EntityDespawn` control messages.
- **Priority & Bandwidth Budgeting (Production):** Entities within `WorldSnapshot` datagrams are prioritized by distance, line-of-sight/combat relevance, and time since last update so crowded capital cities degrade smoothly (distant idle players drop to 5–10 Hz while nearby combat targets stay at 30 Hz).

---

## 6. Gateway Routing & Zone Transfer Messages (Phase 6+)

When `mmo-gateway` is introduced between clients and Zone Servers:
- Clients still speak the exact same `mmo-protocol` messages.
- Internal **Gateway ↔ Zone** messages wrap client frames in a `RoutedEnvelope { session_id, zone_id, ownership_epoch, payload }`.
- Seamless zone transfers emit no client disconnect; the Gateway swaps the active target Zone Server atomically on `RouteUpdated` and transparently merges any border-visible entity updates.
- Portal/Instance transitions send a reliable `ZoneTransfer { target_zone_id, world_seed, spawn_position }` control message so the client loads the new map's static colliders before resuming input transmission.
