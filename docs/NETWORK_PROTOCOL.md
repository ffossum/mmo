# Network Protocol & Replication Specification (`lightyear 0.31`)

## 1. Networking Stack Overview

Client ↔ Zone Server networking uses **[`lightyear` `0.31`](https://crates.io/crates/lightyear)** (native Bevy `0.20` ECS networking) so we get production-grade prediction, rollback reconciliation, remote entity interpolation, binary delta compression, packet splitting, and bandwidth management out of the box.

- **Transport:** `lightyear` UDP (`netcode`) or QUIC/WebTransport for native desktop clients (encrypted & authenticated via connection tokens; unreliable datagrams for ticks/snapshots + reliable ordered channels for control/events).
- **Serialization:** Compact binary serialization + delta compression managed by `lightyear` (eliminates JSON MTU bottlenecks automatically and keeps snapshot bandwidth low in crowded zones).
- **Debugging & Inspection:** Instead of raw JSON on the wire, inspect live replicated state and protocol traffic via `tracing` structured logs, `lightyear` diagnostics/metrics, and client debug HUD overlays (`F3`).
- **Network Condition Simulation:** `lightyear`'s built-in `LinkConditioner` injects artificial RTT latency, jitter, and packet loss directly in automated tests and dev runs.

---

## 2. Shared Protocol Crate (`mmo-protocol`)

`mmo-protocol` defines the contract compiled into both `mmo-server` and `mmo-client`:

### Core Domain IDs
- `EntityId(u64)`, `ZoneId(u32)`, `SessionId(u64)`, `CharacterId(u64)`, `OwnershipEpoch(u64)`, `Tick(u64)`.

### Replicated Components & Prediction/Interpolation Modes
Registered identically on server and client via a shared `ProtocolPlugin` in `mmo-protocol`:

| Component | Replication Mode (Local Player) | Replication Mode (Remote Players) | Purpose |
| :--- | :--- | :--- | :--- |
| `NetEntityId` | Confirmed (immutable) | Confirmed (immutable) | Stable network identity across logs, UI, and zone handoffs |
| `PlayerAppearance` | Confirmed (immutable) | Confirmed (immutable) | Display name, geometric archetype, RGBA color |
| `CharacterState` (`position`, `velocity`, `yaw`, `grounded`) | **`Predicted`** (with visual `Correction` smoothing) | **`Interpolated`** (buffered render delay) | Authoritative kinematic state stepped in `mmo-sim` |

### Client Inputs (`InputCommand`)
- Sampled at 30 Hz `FixedUpdate` and sent redundantly by `lightyear`'s input plugin so single-packet drops rarely stall server stepping:
  - `move_forward: f32` (sanitized & clamped)
  - `move_right: f32` (sanitized & clamped)
  - `yaw: f32` (finite angle)
  - `jump: bool`
- Server always sanitizes incoming inputs (`InputCommand::sanitized`) before stepping `mmo-sim`.

### Channels & Control Messages
- **`ControlChannel` (Reliable, Ordered):**
  - `ClientHello { protocol_version, display_name }`
  - `ServerWelcome { session_id, zone_id, player_entity_id, world_seed, tick_rate_hz }`
  - `ZoneHandoff { target_zone_id, target_addr, handoff_token, spawn_position }` (Phase 5+)
  - `ClientGoodbye { reason }`
- **State Replication & Input Channels (Unreliable / Sequenced):** Managed internally by `lightyear` with automatic packet splitting, delta compression, and bandwidth priority budgeting.

---

## 3. Tick Synchronization & Bandwidth Control

- **Fixed Simulation Rate:** **`30 Hz`** (`dt = 1/30 s`) on both server and client `FixedUpdate`.
- **Clock & Input Buffering:** `lightyear` handles client-to-server tick synchronization, adaptive time-dilation pacing for clock drift, and server-side input buffering automatically.
- **Replication Send Rate:** Configurable independently of simulation rate (e.g., `20–30 Hz` for nearby active entities, lower for distant/idle entities via priority accumulation).

---

## 4. Spatial Interest Management (AOI) & Capital City Scaling (Phase 4+)

Because realms have **no zone layering**, crowded capital cities (300–600+ players) rely on a **2D Uniform Spatial Grid** paired with `lightyear`'s visibility filtering (`NetworkVisibility` / rooms) and priority budgeting:

- **Spatial Grid:** `32m × 32m` cells over $(X, Z)$.
- **Visibility Hysteresis:** Enter AOI at `96m`, exit AOI at `112m` (prevents spawn/despawn churn when strafing along a boundary).
- **Dynamic Priority & Rate-Decaying Tiers:**
  - **Tier 0 (Party / Raid / Current Target):** Highest priority, full send rate (`20–30 Hz`).
  - **Tier 1 (Nearby Moving, `< 25m`):** High priority (`10–15 Hz`).
  - **Tier 2 (Mid-Range or Idle, `25m–96m`):** Low priority (`2–5 Hz` or change-only).
  - **Hard Visible Cap per Client:** Closest ~80–120 non-party players prioritized under extreme crowds, guaranteeing bounded per-client bandwidth and frame time.

---

## 5. Multi-Zone Handoff & Border Ghosts (Phase 5+)

`lightyear` manages a single Client ↔ Zone Server connection cleanly; Option 3 Distributed Zones layer on top via two lightweight mechanisms outside `lightyear`:

1. **Border Ghost Sync (Zone ↔ Zone over Internal Bus):**
   - Zones publish lightweight transform updates for entities inside their non-combat border overlap band (~50m) to adjacent zones via an internal pub/sub bus (NATS or Redis Streams).
   - The receiving Zone Server spawns read-only ghost entities (`Interpolated` only) into its `lightyear` world so players approaching a zone border see neighbors on the other side seamlessly.
2. **Signed Token Handoff (Border Corridor + Hysteresis):**
   - Crossing the border by `+8m` triggers `OwnershipEpoch` increment and state transfer from Zone A → Zone B.
   - Zone A sends a reliable `ZoneHandoff` message with a short-lived signed token and Zone B's address; the client seamlessly disconnects/reconnects its `lightyear` session to Zone B (with zero combat interruption since borders are non-combat corridors).
