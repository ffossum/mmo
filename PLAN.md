# PLAN.md — Long-Term Roadmap

Sequential, verifiable engineering phases evolving from a clean Rust/Bevy technical PoC to the **Realm-Based Distributed Zones** goal architecture described in [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md).

---

## [x] Phase 0: Goal Architecture & Repository Governance
**Goal:** Establish the target technical architecture, lock core architectural decisions, and initialize the multi-agent documentation workflow.
**Dependencies:** None.
**Completed Deliverables:**
- [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md), [docs/NETWORK_PROTOCOL.md](./docs/NETWORK_PROTOCOL.md), [docs/SIMULATION_AND_PHYSICS.md](./docs/SIMULATION_AND_PHYSICS.md), [docs/PERSISTENCE_AND_SERVICES.md](./docs/PERSISTENCE_AND_SERVICES.md)
- [docs/topology-options/README.md](./docs/topology-options/README.md) (4-option topology comparison)
- `AGENTS.md` (<150 lines), `PLAN.md`, `TASKS.md`, `DECISION_LOG.md`
**Definition of Done:**
- `wc -l AGENTS.md` reports `< 150` lines.
- All architecture docs, governance files, and cross-file links exist and match locked decisions in `DECISION_LOG.md`.

---

## [ ] Phase 1: Cargo Workspace, Protocol Core & Shared `avian3d` Simulation
**Goal:** Scaffold the Rust workspace and implement deterministic 30 Hz headless movement, terrain generation, and `avian3d` character collision in `mmo-sim`, plus wire types and `JsonCodec` in `mmo-protocol`.
**Dependencies:** Phase 0.
**Key Deliverables:**
- Workspace `Cargo.toml` pinning `bevy 0.20`, `avian3d 0.8`, `quinn 0.11`, `serde`, `serde_json`, `tokio`, `tracing`.
- `crates/mmo-protocol`: core IDs (`EntityId`, `ZoneId`, `SessionId`, `OwnershipEpoch`), PoC message enums (`ClientHello`, `ServerWelcome`, `EntitySpawn`, `EntityDespawn`, `InputBundle`, `WorldSnapshot`), `Codec` trait + `JsonCodec`.
- `crates/mmo-sim`: headless Bevy plugin + `avian3d` static heightfield/obstacle terrain from `WorldSeed`, deterministic kinematic capsule controller (`step_character`) with ground check, jumping, gravity, slopes, and collide-and-slide.
- Stub binaries `crates/mmo-server` and `crates/mmo-client` compiling cleanly.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test -p mmo-protocol -p mmo-sim` passes, including:
  - JSON round-trip serialization tests for all protocol message variants.
  - Determinism test: two independent headless `mmo-sim` Bevy worlds fed identical `InputCommand` sequences produce identical positions/velocities (`< 1e-5m` error).
  - Physics behavior tests: character lands on terrain, climbs walkable slopes (`<= 45°`), stops at walls/steep slopes, and jumps cleanly.
- `cargo check -p mmo-server` succeeds with zero rendering/windowing dependencies (`cargo tree -p mmo-server` excludes `bevy_winit` and `bevy_render`).

---

## [ ] Phase 2: QUIC (`quinn`) Transport & Async-to-Bevy Bridge
**Goal:** Build `crates/mmo-net` with `quinn` reliable length-prefixed control streams and unreliable datagrams using `Codec`, plus self-signed dev TLS certificates and bounded channels for Bevy integration.
**Dependencies:** Phase 1.
**Key Deliverables:**
- `crates/mmo-net`: `QuicServerEndpoint`, `QuicClientEndpoint`, `SessionConnection`, framing for control streams (4-byte length prefix, max frame guard) and datagrams (MTU check).
- Dev self-signed certificate generation (`rcgen`) gated to dev/test configuration.
- Configurable fault-injection wrapper (artificial latency, jitter, packet drop) for Phase 4 reconciliation tests.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test -p mmo-net` passes automated localhost QUIC integration tests verifying:
  - Client ↔ Server handshake (`ClientHello` / `ServerWelcome`) over reliable stream.
  - High-rate `InputBundle` and `WorldSnapshot` exchange over unreliable datagrams.
  - Graceful disconnect and abrupt drop cleanup without panics or leaked tasks.

---

## [ ] Phase 3: Server-Authoritative Multiplayer Movement & 3D Geometric Client
**Goal:** Deliver the first end-to-end playable multiplayer loop: headless Bevy server simulating multiple players on the shared terrain, and a native desktop Bevy 3D client rendering geometric characters and landscape.
**Dependencies:** Phase 2.
**Key Deliverables:**
- `crates/mmo-server`: headless 30 Hz Bevy app accepting QUIC clients, spawning capsule players on the shared terrain, consuming `InputBundle`s in `FixedUpdate`, and broadcasting `EntitySpawn`/`EntityDespawn` + `WorldSnapshot`s.
- `crates/mmo-client`: native Bevy 3D app rendering procedural heightfield terrain + geometric obstacles + capsule characters with facing visors, Classic WoW–style orbit camera (LMB orbit, RMB turn + WASD/Space), sending `InputBundle`s over QUIC.
- Headless server integration test spawning 2 simulated clients moving simultaneously and verifying mutually visible authoritative position updates.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace` passes including the 2-client headless multiplayer movement integration test.
- Manual smoke check: launch `cargo run -p mmo-server` and 2 instances of `cargo run -p mmo-client`; both geometric characters see each other move and jump across the landscape.

---

## [ ] Phase 4: Client-Side Prediction, Reconciliation & Remote Interpolation (PoC Milestone Complete)
**Goal:** Make movement feel crisp under real-world latency and packet loss via full client-side prediction (CSP), deterministic rollback/replay reconciliation with visual smoothing, and remote entity interpolation.
**Dependencies:** Phase 3.
**Key Deliverables:**
- Client input ring buffer (cap 128) storing `(seq, InputCommand, PredictedState)`.
- Local `mmo-sim` prediction in `FixedUpdate` + server snapshot reconciliation (`last_processed_input_seq` rewind + replay + exponential visual error decay).
- Remote entity interpolation buffer (100 ms render delay, linear/slerp interpolation, 150 ms max extrapolation cap).
- Client debug HUD (`F3` toggle) showing RTT, server tick offset, reconciliation count, and optional authoritative ghost wireframe.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace` passes simulated-network reconciliation tests under **100 ms RTT ± 20 ms jitter + 5% datagram loss**, verifying:
  - Client converges within `< 0.05m` of authoritative server state after input stops.
  - Forced server correction (e.g., server teleport / wall bump) reconciles cleanly without oscillation.
  - Remote interpolation advances monotonically without NaNs or unbounded extrapolation.

---

## [ ] Phase 5: Storage Trait (`mmo-storage`), SQLite Persistence & Spatial Interest Management
**Goal:** Add trait-abstracted persistence (saving/restoring character positions across reconnects and restarts) and 2D spatial grid AOI culling so server bandwidth scales with local density rather than total player count.
**Dependencies:** Phase 4.
**Key Deliverables:**
- `crates/mmo-storage`: `CharacterRepository` trait with `OwnershipEpoch` fencing, `InMemoryStore`, and `SqliteStore` (with embedded migrations).
- Server async checkpointing + disconnect/shutdown flush without blocking the 30 Hz tick loop.
- 2D spatial grid AOI (`32m` cells, `96m` enter / `112m` exit hysteresis) emitting `EntitySpawn`/`EntityDespawn` dynamically.
- Headless bot load-test harness benchmarking tick duration with 100+ simulated moving clients.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test -p mmo-storage` passes CRUD + `OwnershipEpoch` stale-write rejection tests against both `InMemoryStore` and `SqliteStore`.
- `cargo test -p mmo-server` passes AOI enter/exit culling tests and reconnect persistence tests.
- Load harness benchmark runs 100 headless bots on localhost while keeping server p95 tick time `< 16ms` (under half the 33.3ms budget).

---

## [ ] Phase 6: Gateway Extraction & Seamless Two-Zone Distributed Handoff
**Goal:** Validate the core Option 3 distributed-zones architecture: extract `mmo-gateway` and run two adjacent `mmo-server` zones with border ghost visibility and seamless hysteresis handoff without disconnecting the client.
**Dependencies:** Phase 5.
**Key Deliverables:**
- `crates/mmo-gateway`: standalone QUIC edge proxy routing client sessions to authoritative Zone Servers via internal envelopes.
- Zone border configuration (overlap band + 8m hysteresis), read-only ghost entity replication across adjacent zones, and `OwnershipEpoch`-fenced handoff protocol.
- Automated multi-process integration test: client walks across the Zone 1 ↔ Zone 2 boundary and back, sees a stationary entity across the border before crossing, and completes handoff with zero disconnect and continuous movement.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace` passes the 2-zone seamless handoff + border ghost visibility integration test.

---

## [ ] Phase 7+: Production Realm Evolution (Post-PoC Horizon)
**Goal:** Evolve the validated distributed-zone foundation into a full Classic WoW–inspired realm.
**Dependencies:** Phase 6.
**Planned Sub-Phases (to be detailed when Phase 6 completes):**
- **7A — Binary Delta Wire Codec:** Swap `JsonCodec` for a compact binary codec with quantized transforms and delta compression behind the existing `Codec` trait.
- **7B — PostgreSQL & Redis/Valkey Backend:** Implement `PostgresStore` for `mmo-storage` and Redis/Valkey session/presence/zone registry + pub/sub.
- **7C — Instance Servers & Portal Transfers:** On-demand dungeon/raid Bevy processes + explicit portal handoff protocol.
- **7D — Classic WoW Core Gameplay Loop:** Tab-targeting, server-authoritative combat & Global Cooldown (GCD), spell casting, buffs/auras, NPC AI/aggro/leashing.
- **7E — Realm Social & Economy Services:** Auth/Character Select service, cross-zone chat, parties/raids, guilds, mail, and transactional Auction House.
