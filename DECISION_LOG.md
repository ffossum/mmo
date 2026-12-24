# DECISION_LOG.md — Architectural Decision Record

Concise log of major architectural decisions and non-obvious constraints so future sessions build consistently rather than undoing settled choices.

---

### ADR-001: Rust + Bevy (`0.20`) for Both Client and Headless Server
- **Date:** 2026-12-24
- **Status:** Accepted
- **Decision:** Write both the desktop client and headless simulation servers in Rust using Bevy ECS (`0.20`).
- **Rationale:** Sharing `mmo-sim` directly between server and client eliminates language/engine drift for client-side prediction and collision. Bevy's ECS provides clean modularity and multi-threaded scheduling.
- **Constraint:** `mmo-sim` and `mmo-server` must strictly depend only on headless Bevy features—never `bevy_render` or `bevy_winit`.

### ADR-002: Realm-Based Distributed Zones + Dedicated Instance Servers (Option 3)
- **Date:** 2026-12-24
- **Status:** Accepted
- **Decision:** Target a Realm-Based Distributed Zone topology (~2k–5k+ CCU per realm): stateless Gateway fleet, static Zone Servers partitioning continents along geographic chokepoints (with border ghost entities + hysteresis handoff), ephemeral Instance Servers for dungeons/raids, and out-of-band Auth/Social services. (See `docs/topology-options/` for evaluated alternatives.)
- **Rationale:** Full server-authoritative `avian3d` physics bottlenecks a single-world monolith early. Static zones scale `avian3d` horizontally while preserving Classic WoW's seamless continents and tight-knit realm communities without the extreme complexity of dynamic spatial meshing.
- **Constraint:** Include `ZoneId`, `SessionId`, and `OwnershipEpoch` abstractions from Phase 1 so the PoC evolves smoothly into Gateway + Multi-Zone without rewriting client networking.

### ADR-003: Native Desktop Clients Only
- **Date:** 2026-12-24
- **Status:** Accepted
- **Decision:** Target native desktop platforms (macOS, Windows, Linux) only; do not target Web/WASM browsers.
- **Rationale:** Unlocks raw `quinn` QUIC UDP sockets, native multi-threading for Bevy + `avian3d`, and full desktop rendering without WebTransport/WASM constraints.

### ADR-004: QUIC (`quinn`) Transport with Reliable Streams + Unreliable Datagrams
- **Date:** 2026-12-24
- **Status:** Accepted
- **Decision:** Use QUIC via `quinn` (`0.11`) as the network transport from the PoC onward—reliable length-prefixed control streams for handshake/spawn/events and unreliable datagrams for `InputBundle` and `WorldSnapshot`.
- **Rationale:** Built-in TLS 1.3 encryption, multiplexed streams, and unreliable datagrams eliminate TCP head-of-line blocking for real-time movement while keeping a single unified transport library.
- **Constraint:** Keep unreliable datagram payloads `<= 1200` bytes; run `quinn` on an async `tokio` runtime bridged via bounded channels so I/O never stalls the 30 Hz Bevy tick.

### ADR-005: Swappable `Codec` Trait Starting with Human-Readable JSON (`JsonCodec`)
- **Date:** 2026-12-24
- **Status:** Accepted
- **Decision:** Abstract wire serialization behind `mmo_protocol::Codec` and start with `JsonCodec` (`serde_json`) for the PoC; replace with a compact binary/delta codec in Phase 7.
- **Rationale:** Human-readable JSON makes debugging handshakes, snapshots, and prediction errors trivial during early development, while the `Codec` boundary keeps the future binary swap isolated to `mmo-protocol`.
- **Constraint:** Never hardcode `serde_json` outside `mmo-protocol`.

### ADR-006: Server-Authoritative Movement with CSP, Reconciliation & Remote Interpolation on `avian3d`
- **Date:** 2026-12-24
- **Status:** Accepted
- **Decision:** Use `avian3d` (`0.8`) in `mmo-sim` at a fixed `30 Hz` step for server-authoritative movement, with client-side prediction (CSP), rewind/replay reconciliation + visual smoothing, and 100 ms buffered remote entity interpolation. Implement characters as `RigidBody::Kinematic` capsules using `avian3d` `SpatialQuery` collide-and-slide against static `avian3d` terrain/obstacle colliders.
- **Rationale:** Kinematic collide-and-slide on top of `avian3d`'s spatial queries delivers crisp Classic WoW movement feel (instant acceleration, slope limits, step-up, no player-pushing exploits) and fast, deterministic single-frame replay during reconciliation.

### ADR-007: Trait-Abstracted Storage (`mmo-storage`), SQLite → PostgreSQL + Redis/Valkey
- **Date:** 2026-12-24
- **Status:** Accepted
- **Decision:** Abstract all persistence behind async repository traits in `mmo-storage`. Start with `InMemoryStore` (Phase 1–4) and `SqliteStore` (Phase 5) for zero-infra local development, targeting PostgreSQL (ACID source of truth) + Redis/Valkey (sessions/presence/pubsub) in production.
- **Constraint:** All character state writes must enforce monotonic `OwnershipEpoch` fencing to prevent split-brain overwrites or item duplication during zone handoffs.

### ADR-008: Custom Bevy ECS Replication & Spatial Interest Management
- **Date:** 2026-12-24
- **Status:** Accepted
- **Decision:** Build a lightweight custom Bevy replication layer and 2D spatial grid AOI over `mmo-net` + `mmo-protocol` rather than adopting an all-in-one high-level networking crate (`lightyear` / `bevy_replicon`).
- **Rationale:** Gives full control over human-readable JSON framing, MMO-specific AOI bandwidth budgets, Gateway multiplexing, and seamless cross-zone ghost/handoff protocols.

### ADR-009: Headless Bevy `0.20` / `avian3d 0.8` Feature Flags & Heightfield Grid Convention
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:** Configure `mmo-sim` and `mmo-server` with `bevy = { default-features = false, features = ["std"] }` and `avian3d = { default-features = false, features = ["3d", "parry-f32", "default-collider"] }`. In `WorldTerrainConfig::build_height_grid`, enforce square subdivision counts (`subdivisions_x == subdivisions_z`) and iterate outer over `X`, inner over `Z`.
- **Rationale:** `avian3d 0.8` has no standalone `f32` feature (`parry-f32` selects `f32`), and `Collider::heightfield` flattens `Vec<Vec<f32>>` linearly into `parry3d`'s column-major `Array2` (`flat_index = iz + ix * nrows`). Keeping square subdivisions and outer-`X`/inner-`Z` layout guarantees exact geometric alignment between `sample_height(x, z)`, physics colliders, and future Phase 3 client terrain meshes.
- **Constraint:** Headless `mmo-sim` tests must set `TimeUpdateStrategy::ManualDuration(fixed_step)` so `MinimalPlugins`'s `TimePlugin` advances deterministically by exactly 1 fixed tick per `app.update()`.
