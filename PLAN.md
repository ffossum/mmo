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

## [x] Phase 1: Cargo Workspace, Protocol Core & Shared `avian3d` Simulation
**Goal:** Scaffold the Rust workspace and implement 30 Hz headless movement, terrain generation, and minimal `avian3d` character collision in `mmo-sim`, plus domain IDs and base message types in `mmo-protocol`.
**Dependencies:** Phase 0.
**Completed Deliverables:**
- Root `Cargo.toml` (edition 2024, resolver 3) + `.gitignore`, pinning `bevy 0.20.1`, `avian3d 0.8.0`, `serde`, `thiserror`, `tracing`.
- `crates/mmo-protocol`: strongly-typed IDs (`EntityId`, `ZoneId`, `SessionId`, `CharacterId`, `OwnershipEpoch`, `Tick`) and sanitized `InputCommand`.
- `crates/mmo-sim`: headless `MmoSimPlugin` (30 Hz `FixedUpdate`, minimal `avian3d` spatial-query plugin subset per ADR-012), deterministic `WorldTerrainConfig` heightfield + static obstacles, kinematic capsule controller `step_character` with cached collider and idle physics sleep.
- Headless `crates/mmo-server` and native desktop `crates/mmo-client` binaries compiling cleanly.
**Definition of Done (Verified):**
- `cargo fmt --all -- --check` — passed.
- `cargo clippy --workspace --all-targets -- -D warnings` — passed (0 warnings).
- `cargo test --workspace` — passed (`mmo-protocol` + `mmo-sim` heightfield landing, wall blocking/step-up, jumping, walkable slope traversal, and idle sleep tests).
- `cargo check -p mmo-server` + `cargo tree -p mmo-server` — verified zero `bevy_render` or `bevy_winit` dependencies.

---

## [x] Phase 2: `lightyear 0.31` Networking, Shared Protocol & Headless Integration
**Goal:** Integrate **`lightyear 0.31`** across `mmo-protocol`, `mmo-server`, and `mmo-client` for server-authoritative movement replication, client-side prediction (CSP), rollback reconciliation, and remote entity interpolation—verified end-to-end with headless integration tests and `LinkConditioner`.
**Dependencies:** Phase 1 (uses `SimSet::Input` → `SimSet::Step` → `SimSet::PostStep` per ADR-013).
**Completed Deliverables:**
- Added `lightyear 0.31.0` (`netcode`, `udp`, `replication`, `prediction`, `interpolation`, `input_native`) across workspace; removed superseded custom `JsonCodec`.
- `crates/mmo-protocol`: `MmoProtocolPlugin` registering `ControlChannel` (`ClientHello` / `ServerWelcome`), `InputPlugin<InputCommand>`, `NetEntityId`, `PlayerAppearance`, and `CharacterState` (`replicate().predict().with_rollback_condition(...)` + shortest-arc `lerp_character_state` interpolation).
- `crates/mmo-server`: headless `MmoServerPlugin` (`StatesPlugin` + `ServerPlugins` + `MmoProtocolPlugin` + `MmoSimPlugin`), ephemeral/configured UDP binding, `NetcodeServer`, `Replicate`/`PredictionTarget`/`InterpolationTarget`/`ControlledBy`, and `ActionState` → `PendingInput` bridge in `SimSet::Input`.
- `crates/mmo-client`: headless-safe `MmoClientNetPlugin` (`ClientPlugins` + `PredictionManager` + `MmoProtocolPlugin` + `MmoSimPlugin`) with `DesiredInput`, `LocalPlayerEntity`, `ReceivedWelcome`, `Predicted` input attachment, and `Interpolated` transform sync.
- `crates/mmo-server/tests/networking.rs`: localhost 2-client movement/jump/replication integration test + `LinkConditioner` (100 ms RTT ± 20 ms jitter + 5% loss) convergence & forced-correction reconciliation test.
**Definition of Done (Verified):**
- `cargo fmt --all -- --check` — passed.
- `cargo clippy --workspace --all-targets -- -D warnings` — passed (0 warnings).
- `cargo test --workspace` — passed (`3/3` `mmo-protocol`, `6/6` `mmo-sim`, `2/2` `mmo-server` networking integration tests).
- `cargo tree -p mmo-server` — verified zero `bevy_render` or `bevy_winit` dependencies.

---

## [x] Phase 3: Playable 3D Geometric Client (PoC Milestone Complete)
**Goal:** Deliver the complete visual & interactive tech PoC: native desktop Bevy 3D client rendering the simple geometric landscape and capsule characters with Classic WoW–style controls, smooth `lightyear` CSP/correction, remote interpolation, and debug HUD.
**Dependencies:** Phase 2.
**Completed Deliverables:**
- `crates/mmo-client`:
  - `src/world.rs`: procedural 3D terrain `Mesh` sampled directly from `WorldTerrainConfig::sample_height(x, z)` (checkered central plaza + slope/elevation-shaded rolling hills) + geometric cuboid obstacle meshes + directional sun shadows & `GlobalAmbientLight`.
  - `src/characters.rs`: colored capsule characters (`0.4m` radius / `1.0m` cylinder) with front facing visor & backpack accent, 30 Hz `FixedUpdate` frame interpolation (`overstep_fraction`) + exponential visual rollback error decay, smooth remote `Interpolated` rendering, and `F4` logical ghost toggle.
  - `src/camera.rs` & `src/input.rs`: Classic WoW third-person orbit camera (scroll zoom, terrain floor clearance, LMB orbit, RMB turn + strafe, LMB+RMB run, A/D turn, Q/E strafe, frame-latched Space jump).
  - `src/hud.rs` & `src/net.rs`: `F3` telemetry HUD (connection status, RTT, zone/session/entity IDs, position/speed/grounded, remote player names), deferred initial connect past shader compilation, 15 s Netcode timeout, and manual `R` reconnect.
- `crates/mmo-sim` & `crates/mmo-server`: 12-slot obstacle-free circular spawn ring (`WorldTerrainConfig::spawn_point_for_slot`), decoupled `4 ms` server I/O poll cadence (`SERVER_IO_POLL_INTERVAL`) keeping `FixedUpdate` & `ReplicationMetadata` strictly at 30 Hz.
**Definition of Done (Verified):**
- `cargo fmt --all -- --check` — passed.
- `cargo clippy --workspace --all-targets -- -D warnings` — passed (0 warnings).
- `cargo test --workspace` — passed (`13/13`: `1/1` `mmo-client`, `3/3` `mmo-protocol`, `2/2` `mmo-server` networking, `7/7` `mmo-sim` including 12-slot spawn ring clearance).
- `cargo tree -p mmo-server` — verified zero `bevy_render` or `bevy_winit` dependencies.
- Manual 2-client smoke test — verified live on macOS (`mmo-server` + 2 `mmo-client` instances: movement, jumping, hills, obstacles, camera controls, mutual visibility, ~10–15 ms localhost RTT, and reconnects).

---

## [ ] Phase 4: Core Gameplay Vertical Slice (Single Zone)
**Goal:** Build and iterate on the core moment-to-moment gameplay loop on a single Zone Server before adding PostgreSQL persistence and AOI—locking in the movement and combat style (e.g., tab-targeting vs. aimed action combat via experimentation) and validating cave/mesh geometry while preserving `CharacterId`, `ZoneId`, and `OwnershipEpoch` boundaries so state remains persistence- and handoff-ready (ADR-016, ADR-017).
**Dependencies:** Phase 3.
**High-Level Scope (concrete implementation details investigated in `TASKS.md` when starting the phase):**
- Evaluate and lock in the core movement/combat feel (including whether `lightyear_avian3d` lag compensation is needed for aimed attacks).
- Core character stats, health/resources, abilities/cooldowns, and server-authoritative combat resolution keyed by `CharacterId` (in-memory until Phase 5).
- Basic NPCs (spawning, aggro/combat, leashing, respawns) and minimal in-memory loot/inventory.
- Geometry pipeline support for caves/overhangs and full static-mesh (`Collider::trimesh`) zone landscapes without requiring a heightmap.
- Gate `DEV_PRIVATE_KEY` behind an explicit dev-only feature/module so production builds cannot accidentally ship a hardcoded signing key.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace` passes automated server-authoritative combat, NPC, inventory, and cave/mesh collision tests.
- Playable 2-client vertical slice verified on localhost (movement, combat against NPCs, loot/inventory, cave/mesh traversal).

---

## [ ] Phase 5: Persistence (`mmo-storage`), Spatial Interest Management (AOI) & Load Benchmark
**Goal:** Persist the real Phase 4 gameplay state via trait-abstracted PostgreSQL storage (`InMemoryStore` + `PostgresStore`, skipping SQLite per ADR-015) with `OwnershipEpoch` fencing, and add spatial interest management (AOI) aligned with `lightyear`/`bevy_replicon` visibility across players, NPCs, and combat events—validated by a 100+ bot load harness against the real simulation loop (ADR-011, ADR-016, ADR-017).
**Dependencies:** Phase 4.
**High-Level Scope (detailed in `TASKS.md` when Phase 5 starts):**
- `crates/mmo-storage`: async repository traits with `OwnershipEpoch` fencing, normalized `accounts` + `characters` (+ inventory/state) schema keyed by `CharacterId`, `InMemoryStore`, `PostgresStore` (`sqlx`), and local dev PostgreSQL setup.
- Non-blocking persistence integration in `mmo-server` (load on connect, periodic dirty checkpointing, disconnect/shutdown flush without blocking the 30 Hz loop).
- Spatial AOI & visible-entity budgeting integrated with `lightyear`/`bevy_replicon` per-client visibility (working together with `set_if_neq` idle suppression across players, NPCs, and combat events).
- Headless 100+ bot load-test harness benchmarking server tick duration with a realistic mix of moving, idle, and combat-active entities.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test -p mmo-storage` passes CRUD + `OwnershipEpoch` stale-write rejection tests against `InMemoryStore` (always) and `PostgresStore` (when `DATABASE_URL` is configured).
- `cargo test -p mmo-server` passes reconnect persistence (position, stats, inventory) and AOI visibility culling tests.
- Load harness runs 100 headless bots on localhost while keeping server p95 tick time `< 16 ms` (under half the 33.3 ms budget).

---

## [ ] Phase 6: Multi-Zone Distributed Handoff Prototype
**Goal:** Validate the distributed-zones architecture (ADR-001, ADR-011) with real gameplay state: run two adjacent `mmo-server` zones separated by a non-combat transition corridor with cross-border ghost visibility and `OwnershipEpoch`-fenced seamless client handoff.
**Dependencies:** Phase 5.
**High-Level Scope (detailed in `TASKS.md` when Phase 6 starts):**
- Zone-local `(ZoneId, Vec3)` coordinate boundaries and non-combat transition corridors.
- Inter-zone messaging for read-only border ghost visibility and atomic `OwnershipEpoch`-fenced entity transfer (carrying full persisted/active gameplay state).
- Reliable client handoff flow switching `lightyear` Netcode sessions cleanly between Zone Servers.
- Automated multi-process integration test verifying border ghost observation and seamless crossing.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace` passes the 2-zone border ghost visibility and seamless handoff integration test.

---

## [ ] Phase 7+: Production Realm Evolution
**Goal:** Evolve the validated gameplay and distributed-zone foundation into a full Classic WoW–inspired realm.
**Dependencies:** Phase 6.
**Planned Areas (each scoped into `TASKS.md` when started):**
- **Real-Time Broker & Fleet Coordination:** Introduce a single real-time broker (candidate options: **Valkey** or **NATS** — decision deferred until needed per ADR-016) for zone registry, presence, session handoff coordination, and pub/sub.
- **Instance Servers & Portal Transfers:** On-demand dungeon/raid headless Bevy processes with explicit atomic portal transfers.
- **Auth, Character Select & Realm Services:** Out-of-band services for login/session minting, character management, cross-zone chat, parties/raids, guilds, mail, and transactional Auction House (transport protocol TBD — e.g., HTTPS/JSON, gRPC, or WebSockets).
- **World Content & Asset Pipeline:** Authoring/loading multi-zone terrain, caves, interiors, and full-mesh landscapes shared cleanly between `mmo-sim` and `mmo-client`.
