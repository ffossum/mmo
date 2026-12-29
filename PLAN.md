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

## [x] Phase 4: Core Combat, NPCs & Static Mesh/Cave Geometry (Single Zone)
**Goal:** Lock in the core moment-to-moment combat & movement loop (ADR-018) and static-mesh cave/overhang pipeline (ADR-019) on a single Zone Server while preserving `CharacterId`, `ZoneId`, and `OwnershipEpoch` boundaries so state remains persistence- and handoff-ready (ADR-016, ADR-017, ADR-020).
**Dependencies:** Phase 3.
**Completed Deliverables:**
- `crates/mmo-protocol`: combat protocol (`CombatChannel`, `UnitFaction`, `CombatVitals`, `CastState`, `EnemyTelegraph`, `CombatCooldowns`, `ProjectileState`, `AimData`, `UseAbilityRequest`, `UpdateCastAimRequest`, `CancelCastRequest`, `CombatEvent`, `ActionError`); feature-gated `dev_auth::DEV_PRIVATE_KEY` (`dev-auth` off by default in `mmo-protocol`, opt-out via `--no-default-features` on binaries) + `parse_netcode_key_hex`; `character_id` and `ownership_epoch` in `ServerWelcome`.
- `crates/mmo-sim`: high-angled free-cursor action combat math (`mmo-sim::combat`: melee cleaves, swept 3D projectiles, ground AoEs, enemy telegraphs, `0.65x` cast-while-moving slow, multi-hit indoor ceiling/backface-piercing cursor raycasting, multi-hit walkable floor clamping, and shared 3D eye-to-eye `has_line_of_sight`); pure-Rust headless `.col.glb` → `avian3d::Collider::trimesh` loader + `WorldGeometrySource` (`mesh_collider.rs`) and real North Cave (`assets/models/props/cave/cave.col.glb`) integration.
- `crates/mmo-server`: server-authoritative combat resolution (`200 ms` input buffer, live cast-aim steering, 30 Hz projectiles), 6 zone NPCs (Training Dummy + 5 hostile NPCs including **Cave Lurker** with 3D LoS aggro, dodgeable cone/circle telegraphs, leashing/evade, death & respawn), and `InMemoryCharacterRegistry` / `ActiveCharacterIdentity` / `CharacterSnapshot` keyed by stable `CharacterId` with monotonic `OwnershipEpoch` fencing (`character_state.rs`).
- `crates/mmo-client`: V Rising–inspired high-angle camera (`~49°` pitch, RMB cursor-lock orbit, combat/cast cursor facing vs. OOC movement facing), unit frames, cast bar, action bar, floating HP bars, popping damage/heal numbers, filling ground telegraphs, North Cave `cave.glb` rendering via Git LFS (`WorldAssetRoot`, automatic `CaveRoof` cutaway, warm interior lighting, wall-aware projectile aiming), and `F3` HUD showing `character_id` / `ownership_epoch`.
**Definition of Done (Verified):**
- `cargo fmt --all -- --check` — passed.
- `cargo clippy --workspace --all-targets -- -D warnings` — passed (0 warnings).
- `cargo check -p mmo-protocol/mmo-server/mmo-client --no-default-features` — passed (zero hardcoded `DEV_PRIVATE_KEY` compiled into production builds).
- `cargo tree -p mmo-server` — verified zero `bevy_render`, `bevy_winit`, or `bevy_gltf` dependencies.
- `cargo test --workspace` — passed (**35/35**: `5/5` `mmo-client`, `4/4` `mmo-protocol`, `1/1` `mmo-server` unit + `4/4` combat + `2/2` networking, `5/5` `mmo-sim` combat + `5/5` mesh_collider + `9/9` simulation).
- Live 2-client localhost smoke test — verified movement, combat against NPCs, North Cave traversal/cutaway/indoor aiming, 3D Cave Lurker LoS, and `CharacterId` reconnect state restoration.

---

## [x] Phase 5: Data-Driven Zone Manifests & Moving Platforms (Elevators & Ships)
**Goal:** Replace hardcoded zone layout with shared plain-text zone manifests and implement deterministic, latency-resilient moving platforms & transports (elevators, lifts, and WoW-style ships) across `mmo-protocol`, `mmo-sim`, `mmo-server`, and `mmo-client` before persistence and multi-zone handoff (ADR-020, ADR-021).
**Dependencies:** Phase 4.
**Completed Deliverables:**
- `assets/zones/zone_01/zone.ron` & `crates/mmo-sim/src/zone_manifest.rs`: Evaluated Bevy Scene Notation (BSN) vs. `.ron` vs. `.toml` (ADR-021), adopted a shared render-free `.ron` `ZoneManifest` schema (`ron 0.12`, supporting `ProceduralPoC` and `TrimeshOnly` terrain, static obstacles/props, client lights, NPC spawns, and moving transports), and migrated all hardcoded Zone 01 layout, North Cave, lights, and 6 NPCs out of Rust.
- `crates/mmo-protocol`: Added `TransportId` (`tr#`) and transport-relative `CharacterState` (`standing_on`, `transport_local_pos`, `transport_local_yaw`), transport-local `should_rollback_character_state`, and safe cross-boundary `lerp_character_state`.
- `crates/mmo-sim`: Added tick-deterministic `f64` cyclic path evaluation (`transport.rs`: `Elevator` ease-in-out shuttles + `WaypointLoop` ships with dock dwells & shortest-arc yaw turns) synced to `lightyear`'s `LocalTimeline`, moved `avian3d`'s `PhysicsSchedule` to `FixedPreUpdate` immediately after `update_transport_colliders` so `SpatialQuery` matches exact tick-`T` colliders during live ticks and rollbacks, and updated `step_character_full` for kinematic carry, boarding/disembarking, jump-off velocity inheritance, `GameLayer::MovingPlatform` + `world_solid_filter()`, and disabled idle sleep while riding.
- `crates/mmo-server` & `crates/mmo-client`: Server NPC spawning from `ZoneManifest`, grounded-static-only safe logout fallback (`character_state.rs`), `TransportVisualsPlugin` rendering `Plaza Lift` (`tr#1`) and multi-deck `Stormwind Ferry` (`tr#2`) at `(T - 1) + overstep_fraction`, deck-locked local/remote `CharacterVisual` transforms ordered `TransportVisualSet -> CharacterVisualSet -> OrbitCamera / FloatingHpBar`, `DeckRoof` cutaway, `world_solid_filter()` aiming/combat, and `F3` HUD transport indicator.
**Definition of Done (Verified):**
- `cargo fmt --all -- --check` — passed.
- `cargo clippy --workspace --all-targets -- -D warnings` — passed (0 warnings).
- `cargo check -p mmo-protocol/mmo-server/mmo-client --no-default-features` — passed.
- `cargo tree -p mmo-server` — verified zero `bevy_render`, `bevy_winit`, or `bevy_gltf` dependencies.
- `cargo test --workspace` — passed (**45/45**: `6/6` `mmo-client`, `5/5` `mmo-protocol`, `2/2` `mmo-server` unit + `4/4` combat + `3/3` networking incl. 100 ms RTT + 5% loss 2-client moving-ship convergence, `5/5` `mmo-sim` combat + `5/5` mesh_collider + `9/9` simulation + `6/6` transports).
- Live 2-client localhost smoke test — verified on macOS riding both `Plaza Lift` and `Stormwind Ferry` together with smooth carry, stairs, aiming, and zero visual sliding or jitter.

---

## [ ] Phase 6: Headless 3D NavMesh Pathfinding & NPC Navigation
**Goal:** Give server-authoritative NPCs true 3D obstacle-aware navigation across terrain, caves, overhangs, pillars, and docks without pulling any GPU or render dependencies into `mmo-server` (ADR-020).
**Dependencies:** Phase 5.
**High-Level Scope (detailed in `TASKS.md` when Phase 6 starts):**
- Headless 3D NavMesh generation/loading from zone static collision geometry (heightfield + `.col.glb` meshes) integrated into `mmo-server` (zero `bevy_render`/`bevy_winit` deps).
- Replace straight-line NPC chase/evade steering with multi-waypoint 3D pathfinding that routes cleanly around walls, pillars, and cave entrances, plus reliable unreachable-target detection & evade fallback.
- Automated headless navigation tests covering chasing around plaza obstacles, routing out of/into the North Cave, and evading home cleanly.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace` passes headless 3D NavMesh generation and NPC obstacle/cave pathfinding tests.
- `cargo tree -p mmo-server` confirms strictly headless build (no `bevy_render` / `bevy_winit`).

---

## [ ] Phase 7: Items, Loot & Inventory
**Goal:** Implement the complete in-memory item, loot, and inventory loop keyed by `CharacterId` (cleanly serializable for Phase 8 PostgreSQL storage) before finalizing the `mmo-storage` schema (ADR-017, ADR-020).
**Dependencies:** Phase 6.
**High-Level Scope (detailed in `TASKS.md` when Phase 7 starts):**
- Data-driven item definitions, stack rules, and basic equipment/stat modifiers.
- Server-authoritative NPC loot tables, world loot drops / corpse interaction, and loot ownership/pickup validation.
- `CharacterId`-keyed player inventory bags and equipment slots with strict server authority and anti-duplication invariants.
- Client loot window, inventory bag UI, item tooltips, and automated server-authoritative loot/inventory integration tests.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace` passes loot drop, pickup, bag management, equipment stat, and anti-duplication/authority tests.
- Live 2-client smoke test looting defeated NPCs, equipping/moving items, and verifying server authority.

---

## [ ] Phase 8: Persistence (`mmo-storage`), Spatial Interest Management (AOI) & Load Benchmark
**Goal:** Persist the real Phase 4–7 gameplay state via trait-abstracted PostgreSQL storage (`InMemoryStore` + `PostgresStore`, skipping SQLite per ADR-015) with `OwnershipEpoch` fencing, add spatial interest management (AOI) across players, NPCs, loot, combat events, and transports, and validate scalability & aimed-combat latency under load (ADR-011, ADR-016, ADR-017, ADR-020).
**Dependencies:** Phase 7.
**High-Level Scope (detailed in `TASKS.md` when Phase 8 starts):**
- `crates/mmo-storage`: async repository traits with `OwnershipEpoch` fencing, normalized `accounts` + `characters` + `inventory`/`equipment` schema keyed by `CharacterId` (including safe logout fallback if standing on a moving transport), `InMemoryStore`, `PostgresStore` (`sqlx`), and local dev PostgreSQL setup.
- Non-blocking persistence integration in `mmo-server` (load on connect, periodic dirty checkpointing, disconnect/shutdown flush without blocking the 30 Hz loop).
- Spatial AOI & visible-entity budgeting integrated with `lightyear`/`bevy_replicon` per-client visibility (working together with `set_if_neq` idle suppression across players, NPCs, loot, combat events, and transports).
- Headless 100+ bot load-test harness benchmarking server tick duration with a realistic mix of moving, idle, and combat-active entities, plus a `100–150 ms` RTT `LinkConditioner` aimed-combat evaluation to decide whether `lightyear_avian3d` lag compensation is needed.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test -p mmo-storage` passes CRUD + `OwnershipEpoch` stale-write rejection tests against `InMemoryStore` (always) and `PostgresStore` (when `DATABASE_URL` is configured).
- `cargo test -p mmo-server` passes reconnect persistence (position, stats, inventory/equipment) and AOI visibility culling tests.
- Load harness runs 100 headless bots on localhost while keeping server p95 tick time `< 16 ms` (under half the 33.3 ms budget).

---

## [ ] Phase 9: Multi-Zone Distributed Handoff Prototype
**Goal:** Validate the distributed-zones architecture (ADR-001, ADR-011) with real gameplay state: run two adjacent `mmo-server` zones (loaded via Phase 5 zone manifests) separated by a non-combat transition corridor with cross-border ghost visibility, `OwnershipEpoch`-fenced seamless client handoff, and cross-zone ship/transport handoff validation.
**Dependencies:** Phase 8.
**High-Level Scope (detailed in `TASKS.md` when Phase 9 starts):**
- Zone-local `(ZoneId, Vec3)` coordinate boundaries and non-combat transition corridors.
- Inter-zone messaging for read-only border ghost visibility and atomic `OwnershipEpoch`-fenced entity transfer (carrying full persisted/active gameplay state).
- Reliable client handoff flow switching `lightyear` Netcode sessions cleanly between Zone Servers (both walking across a border corridor and riding a cross-zone ship).
- Automated multi-process integration test verifying border ghost observation and seamless crossing.
**Definition of Done:**
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace` passes the 2-zone border ghost visibility and seamless handoff integration test.

---

## [ ] Phase 10+: Production Realm Evolution
**Goal:** Evolve the validated gameplay, transport, navigation, and distributed-zone foundation into a full Classic WoW–inspired realm.
**Dependencies:** Phase 9.
**Planned Areas (each scoped into `TASKS.md` when started):**
- **Real-Time Broker & Fleet Coordination:** Introduce a single real-time broker (candidate options: **Valkey** or **NATS** — decision deferred until needed per ADR-016) for zone registry, presence, session handoff coordination, and pub/sub.
- **Instance Servers & Portal Transfers:** On-demand dungeon/raid headless Bevy processes with explicit atomic portal transfers.
- **Auth, Character Select & Realm Services:** Out-of-band services for login/session minting, character management, cross-zone chat, parties/raids, guilds, mail, and transactional Auction House (transport protocol TBD — e.g., HTTPS/JSON, gRPC, or WebSockets).
- **Class Kits & Progression:** Class-specific combat kits (melee combos, dodge rolls, active blocks deferred in ADR-018), XP/leveling, ability unlocks, and quest/dialogue systems.
- **Character Art, Animation & Audio:** Replace geometric capsules with rigged `.glb` characters & skeletal animations from `mmo-assets` (ADR-019), add sound effects/ambience, and expand multi-zone world content & streaming.
