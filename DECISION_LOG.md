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
- **Status:** Accepted (refined by ADR-011)
- **Decision:** Target a Realm-Based Distributed Zone topology (~2k–5k+ CCU per realm): edge routing / session handoff, static Zone Servers partitioning continents along geographic chokepoints (with border ghost entities + hysteresis handoff), ephemeral Instance Servers for dungeons/raids, and out-of-band Auth/Social services. (See `docs/topology-options/` for evaluated alternatives.)
- **Rationale:** Static zones scale server-authoritative `avian3d` physics horizontally while preserving Classic WoW's seamless continents and tight-knit realm communities without the complexity of dynamic spatial meshing.
- **Constraint:** Include `ZoneId`, `SessionId`, and `OwnershipEpoch` abstractions from Phase 1 so the PoC evolves smoothly into Multi-Zone without rewriting gameplay systems.

### ADR-003: Native Desktop Clients Only
- **Date:** 2026-12-24
- **Status:** Accepted
- **Decision:** Target native desktop platforms (macOS, Windows, Linux) only; do not target Web/WASM browsers.
- **Rationale:** Unlocks native UDP/QUIC networking, multi-threading for Bevy + `avian3d`, and full desktop rendering without WASM constraints.

### ADR-004: Custom QUIC (`quinn`) Transport with Reliable Streams + Unreliable Datagrams
- **Date:** 2026-12-24
- **Status:** Superseded by ADR-010 (2026-12-25)
- **Original Decision:** Build a custom `quinn` (`0.11`) transport crate (`mmo-net`).
- **Why Superseded:** Replaced by `lightyear 0.31` to avoid reinventing low-level netcode and reach gameplay content faster without sacrificing technical quality.

### ADR-005: Swappable `Codec` Trait Starting with Human-Readable JSON (`JsonCodec`)
- **Date:** 2026-12-24
- **Status:** Superseded by ADR-010 (2026-12-25)
- **Original Decision:** Use human-readable JSON over unreliable datagrams in the PoC and swap to binary later.
- **Why Superseded:** JSON hits the 1200-byte datagram MTU limit at ~7–8 entities; adopting `lightyear 0.31` provides compact binary serialization, delta compression, and packet splitting out of the box.

### ADR-006: Server-Authoritative Movement with CSP, Reconciliation & Remote Interpolation on `avian3d`
- **Date:** 2026-12-24
- **Status:** Accepted (refined by ADR-010 and ADR-012)
- **Decision:** Use `avian3d` (`0.8`) in `mmo-sim` at a fixed `30 Hz` step for server-authoritative movement, with client-side prediction (CSP), rollback/reconciliation with visual smoothing, and buffered remote entity interpolation. Implement characters as kinematic capsules using `avian3d` `SpatialQuery` collide-and-slide against static `avian3d` terrain/obstacle colliders.
- **Rationale:** Kinematic collide-and-slide on `avian3d` spatial queries delivers crisp Classic WoW movement feel (instant acceleration, slope limits, step-up, no player-pushing exploits) and clean rollback replay.

### ADR-007: Trait-Abstracted Storage (`mmo-storage`), SQLite → PostgreSQL + Redis/Valkey
- **Date:** 2026-12-24
- **Status:** Refined by ADR-015 (2026-12-25)
- **Decision:** Abstract all persistence behind async repository traits in `mmo-storage`. Start with `InMemoryStore` and `SqliteStore` for zero-infra local development, targeting PostgreSQL (ACID source of truth) + Redis/Valkey (sessions/presence/pubsub) in production.
- **Constraint:** All character state writes must enforce monotonic `OwnershipEpoch` fencing to prevent split-brain overwrites or item duplication during zone handoffs.

### ADR-008: Custom Bevy ECS Replication & Spatial Interest Management
- **Date:** 2026-12-24
- **Status:** Superseded by ADR-010 (2026-12-25)
- **Original Decision:** Hand-roll Bevy ECS replication, CSP, reconciliation, and interpolation over `mmo-net`.
- **Why Superseded:** Replaced by `lightyear 0.31` per ADR-010.

### ADR-009: Headless Bevy `0.20` / `avian3d 0.8` Feature Flags & Heightfield Grid Convention
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:** Configure `mmo-sim` and `mmo-server` with `bevy = { default-features = false, features = ["std"] }` and `avian3d = { default-features = false, features = ["3d", "parry-f32", "default-collider"] }`. In `WorldTerrainConfig::build_height_grid`, enforce square subdivision counts (`subdivisions_x == subdivisions_z`) and iterate outer over `X`, inner over `Z`.
- **Rationale:** `avian3d 0.8` has no standalone `f32` feature (`parry-f32` selects `f32`), and `Collider::heightfield` flattens `Vec<Vec<f32>>` linearly into `parry3d`'s column-major `Array2` (`flat_index = iz + ix * nrows`). Keeping square subdivisions and outer-`X`/inner-`Z` layout guarantees exact geometric alignment between `sample_height(x, z)`, physics colliders, and client terrain meshes.
- **Constraint:** Headless `mmo-sim` tests must set `TimeUpdateStrategy::ManualDuration(fixed_step)` so `MinimalPlugins`'s `TimePlugin` advances by 1 fixed tick per `app.update()`.

### ADR-010: Adopt `lightyear 0.31` for Client ↔ Zone Networking, CSP, Reconciliation, Interpolation & AOI
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:** Use **`lightyear 0.31`** (compatible with Bevy `0.20` and headless `MinimalPlugins` servers) for Client ↔ Zone Server transport, binary delta replication, client-side prediction, rollback/reconciliation with visual correction, remote entity interpolation, spatial visibility/AOI filtering, bandwidth prioritization, and `LinkConditioner` network simulation. Keep Auth, Persistence (`mmo-storage`), Social/Economy services, and Zone-to-Zone coordination cleanly decoupled outside `lightyear`.
- **Rationale:** Avoids reinventing subtle low-level netcode (tick drift, jitter buffering, rollback replay, delta compression, MTU splitting) so engineering effort reaches gameplay content much faster while maintaining production-grade networking quality.
- **Constraint:** Keep `mmo-server` strictly headless (`bevy_render` and `bevy_winit` must remain excluded from `cargo tree -p mmo-server`). Zone crossings in Phase 5+ use signed handoff tokens to switch client `lightyear` connections cleanly across Zone Servers, with read-only border ghosts synced Zone ↔ Zone via internal messaging.

### ADR-011: No Cross-Border Combat, No Zone Layering & Crowded Capital City Scaling
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:**
  1. **No cross-border combat:** Static zone borders are placed along narrow non-combat transition corridors/chokepoints; combat, spells, and NPC aggro stay strictly within a single authoritative zone.
  2. **No zone layering/sharding of the same realm:** All players on a realm share one unified world to preserve authentic Classic WoW community feel.
  3. **Crowded capital city scaling:** Handle 300–600+ players in a single capital city via (a) dynamic priority & rate-decaying AOI (distance/movement/social tiers + visible entity cap), (b) idle character physics sleep, (c) dedicated city Zone Server, (d) out-of-band Chat/AH/Mail/Guild/Bank services, (e) sanctuary non-combat rules, and (f) district-spread city layout.

### ADR-012: Minimal `avian3d` Plugin Subset & Pragmatic Portability (No Cross-Platform Bitwise Determinism)
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:** Register only the minimal `avian3d` spatial-query plugin subset in `MmoSimPlugin` (`PhysicsSchedulePlugin`, `ColliderHierarchyPlugin`, `ColliderTransformPlugin`, `ColliderBackendPlugin`, `ColliderTreePlugin`, `SpatialQueryPlugin`, `PhysicsTransformPlugin`), omitting dynamic solver/joint/force/narrowphase plugins until dynamic bodies are needed. Cache the character capsule `Collider` via `OnceLock` and skip spatial queries for idle grounded characters. Do not aim for cross-platform bitwise determinism (rely on tolerant reconciliation smoothing instead); develop/compile targeting local macOS for now while strictly avoiding platform-specific crates or OS APIs so Linux/Windows builds stay clean later.

### ADR-013: Shared `SimSet` Stages (`Input` → `Step` → `PostStep`) in `MmoSimPlugin`
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:** Adopt Option A ([docs/sim-scheduling-options/option-a-sim-sets.md](./docs/sim-scheduling-options/option-a-sim-sets.md)): `MmoSimPlugin` configures `(SimSet::Input, SimSet::Step, SimSet::PostStep).chain()` in `FixedUpdate`, running `step_characters_system` in `SimSet::Step` and `advance_sim_tick` in `SimSet::PostStep`.
- **Rationale:** Aligns directly with `lightyear 0.31`'s `FixedUpdate` rollback schedule so server and predicted client entities execute the exact same movement pipeline without boilerplate duplication.
- **Constraint:** Remote `Interpolated` entities on `mmo-client` must never carry `PendingInput` so `SimSet::Step` only steps simulated/predicted characters.

### ADR-014: `lightyear 0.31` Integration Invariants (Headless `StatesPlugin`, Client `PredictionManager`, Feature Split)
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:**
  1. Headless `MinimalPlugins` apps using `lightyear 0.31` (`bevy_replicon 0.45`) must include `bevy::state::app::StatesPlugin` (enabled via `bevy/bevy_state`, strictly headless).
  2. Client apps must explicitly call `app.init_resource::<PredictionManager>()` to opt into `lightyear`'s prediction history & rollback pipeline (without it, rollback silently does not run).
  3. `mmo-protocol` exposes `client` and `server` pass-through features (`lightyear/client`, `lightyear/server`) so production `mmo-server` compiles server-only while dev-dependencies can run both client and server in headless integration tests.
  4. `CharacterState`, `NetEntityId`, `PlayerAppearance`, and `sim_tick_duration()` live in `mmo-protocol` (re-exported by `mmo-sim`) so replication registration has zero circular dependencies and `mmo-sim` / `lightyear` share the exact 30 Hz `Duration`.

### ADR-015: Skip SQLite — Implement `InMemoryStore` + `PostgresStore` Directly in `mmo-storage`
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:** Skip building an intermediate `SqliteStore`. Implement `InMemoryStore` (for zero-infra unit/integration tests and quick local PoC launches without `DATABASE_URL`) and `PostgresStore` (via `sqlx`, real PostgreSQL migrations, and local `docker-compose.yml` or local Postgres) directly behind `mmo-storage`'s repository traits starting in Phase 4.
- **Rationale:** Avoids throwaway SQLite dialect/migration duplication and tests real PostgreSQL row locking, connection pooling, and multi-process `OwnershipEpoch` fencing from day 1 (especially valuable for Phase 6's two-zone distributed handoff).

### ADR-016: Architectural Refinements — Gameplay-Before-Multi-Zone, Zone-Local Coordinates, Mesh/Cave Landscapes, Netcode/UDP & Single Real-Time Broker
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:**
  1. **Roadmap ordering & high-level phases:** Build the Core Gameplay Vertical Slice (Phase 5) *before* Multi-Zone Distributed Handoff (Phase 6) so zone migration serializes real gameplay state rather than a toy struct. Keep `PLAN.md` phases high-level and investigate/record concrete implementation details in `TASKS.md` only when starting each phase.
  2. **Change-detection hygiene:** Update `CharacterState` via `set_if_neq` in `mmo-sim` so idle sleeping characters trigger zero `Changed<CharacterState>` updates in `lightyear`/`bevy_replicon`.
  3. **Account/Character identity:** Model `accounts` + `characters` keyed by `CharacterId` from Phase 4 and gate `DEV_PRIVATE_KEY` behind a dev-only feature/module.
  4. **Zone-local `f32` coordinates & cave/mesh landscapes:** Address all world positions as zone-local `(ZoneId, Vec3)` to preserve sub-millimeter `f32` precision. Support caves, overhangs, bridges, and landscapes modeled either with chunked heightfields + `Collider::trimesh` props **or** purely as static triangle meshes (`Collider::trimesh`) with no heightmap at all.
  5. **Transport & lean backend infra:** Standardize real-time Client ↔ Zone traffic on **`lightyear` Netcode over UDP**; leave out-of-band Auth/Character/Social protocol open (possible options: HTTPS/JSON, gRPC, WebSockets). Limit backend infra to **PostgreSQL + one real-time broker** (candidate options: **Valkey** or **NATS**; exact broker deferred until multi-server phases).

### ADR-017: Build Core Gameplay Vertical Slice (Phase 4) Before Persistence & Spatial AOI (Phase 5)
- **Date:** 2026-12-25
- **Status:** Accepted
- **Decision:** Swap Phase 4 and Phase 5 in `PLAN.md` so **Phase 4** delivers the Core Gameplay Vertical Slice on a single Zone Server (movement/combat style decision, stats/health, abilities, NPCs, in-memory loot/inventory keyed by `CharacterId`, cave/full-mesh `Collider::trimesh` geometry, plus gating `DEV_PRIVATE_KEY`), and **Phase 5** implements `mmo-storage` (`InMemoryStore` + `PostgresStore`), `lightyear`/`bevy_replicon` Spatial AOI, and the 100+ bot load benchmark against the real gameplay loop.
- **Rationale:**
  1. Designing the initial PostgreSQL schema (`accounts`, `characters`, stats, inventory) *after* the vertical slice avoids immediate migration churn on placeholder transform-only structs.
  2. Locking in the combat model (tab-targeting vs. aimed action combat) and NPC/ability entities *before* AOI ensures visibility culling and the 100-bot benchmark measure realistic server workloads rather than empty capsules.
  3. De-risks game feel and cave/mesh collision geometry earliest, with zero technical dependency on PostgreSQL or AOI.
- **Constraint:** Phase 4 keeps character state cleanly structured in serializable components keyed by `CharacterId` (not ephemeral Netcode `ClientId`) with `ZoneId` / `OwnershipEpoch` boundaries intact so Phase 5 persistence and Phase 6 handoffs slot in cleanly.

### ADR-018: High-Angled Free-Cursor Action Combat & Movement Model
- **Date:** 2026-12-26
- **Status:** Accepted
- **Decision:** After prototyping both Classic WoW tab-targeting and crosshair/free-cursor action combat, adopt a **high-angled free-cursor action combat & movement model** (inspired by V Rising):
  1. **Camera & Cursor:** High-angled third-person orbit camera (`~49°` default pitch, centered on the player) with a free visible cursor; holding RMB temporarily hides & locks the cursor (`CursorGrabMode::Locked`) for smooth camera rotation and restores it on release.
  2. **Movement & Facing:** Camera-relative omni-directional `WASD` at `100%` `RUN_SPEED` (`0.65x` uniformly while casting spells in `mmo-sim`; moving does not interrupt casts—only death or `Esc` cancels). In combat or while casting, the character faces the mouse cursor (or the camera direction while holding RMB); out of combat, the character faces the movement direction when running and stays still when idle.
  3. **Aimed Skillshots & Buffering:** All abilities (`LMB` / `1`–`5`) aim at the cursor's 3D world projection—covering frontal cleave cones, server-authoritative 30 Hz travelling 3D projectiles (`ProjectileState` with swept capsule + `avian3d` static world collision), and ground-targeted AoEs with live mid-cast aim steering (`UpdateCastAimRequest`) plus a `200 ms` (`6`-tick) server-side input buffer.
  4. **Enemy Telegraphs & World-Space Feedback:** Hostile NPCs wind up dodgeable ground telegraphs (`EnemyTelegraph`: frontal cones and ground-slam circles) while planted in place; clients render filling ground telegraphs, floating HP bars, and popping combat numbers.
- **Note on Lag Compensation:** Localhost/LAN skillshots run cleanly without lag compensation; `lightyear_avian3d`'s `LagCompensationPlugin` remains an available follow-up once real internet-RTT testing begins.
- **Constraint:** Keep universal movement/combat mechanics separate from future class-specific kits (melee combos, dodge rolls, active blocks). Always drain `lightyear 0.31` `MessageReceiver<M>` buffers in `Update` using separate per-type queries (lazy receiver attachment + `Last` schedule clearing).

### ADR-019: Asset Pipeline — External Source Files, Git LFS Prepared `.glb`s & Headless `.col.glb` Trimesh Loading
- **Date:** 2026-12-27
- **Status:** Accepted
- **Decision:**
  1. Keep raw source art and audio files (`.blend`, rigs, animations, sculpts, PSDs/KRAs, raw `.wav` masters) in the dedicated companion repository **`ffossum/mmo-assets`** (`../mmo-assets`, tracked via Git LFS); commit prepared runtime assets in `assets/` tracked via **Git LFS** (`.gitattributes` for `.glb`, `.ktx2`, `.png`, audio, fonts) while keeping zone manifests (`.ron`/`.toml`) as plain Git text.
  2. Separate visual meshes (`<name>.glb`, loaded by `mmo-client` via Bevy's `Gltf` loader) from simplified geometry-only collision meshes (`<name>.col.glb`, loaded identically by `mmo-sim` on both `mmo-server` and `mmo-client`).
  3. Add the pure-Rust `gltf` crate (`default-features = false`, `features = ["utils"]`) to `mmo-sim` to parse `.col.glb` node hierarchies and triangle meshes directly into `avian3d::Collider::trimesh` with **zero** `bevy_render`/`bevy_winit` dependencies.
- **Rationale:** Preserves reproducible builds (matching code + meshes + colliders in every commit), avoids raw-art git bloat, avoids physics snagging on high-poly visual geometry, keeps `mmo-server` strictly headless and lean, and unlocks caves, overhangs, and 100% static-mesh landscapes (ADR-016).
- **Reference:** [docs/ASSET_PIPELINE.md](./docs/ASSET_PIPELINE.md).

### ADR-020: Roadmap Restructuring — Moving Platforms & Zone Manifests (Phase 5), 3D NavMesh (Phase 6), and Items/Loot/Inventory (Phase 7) Before Persistence (Phase 8)
- **Date:** 2026-12-27
- **Status:** Accepted
- **Decision:** Refine `PLAN.md` to split and sequence three dedicated gameplay/world phases between Phase 4 (Core Combat, NPCs & Static Mesh/Cave Geometry) and Persistence/AOI (now Phase 8):
  1. **Phase 5 — Data-Driven Zone Manifests & Moving Platforms (Elevators & Ships):** Move hardcoded prop/light/spawn placement into shared plain-text zone manifests (`.ron`/`.toml`) and implement tick-deterministic kinematic platforms + transport-relative `CharacterState` & interpolation in `mmo-protocol` / `mmo-sim`.
  2. **Phase 6 — Headless 3D NavMesh Pathfinding & NPC Navigation:** Replace straight-line NPC steering with headless 3D NavMesh pathfinding generated from static zone collision geometry (heightfield + `.col.glb` caves/obstacles) in `mmo-server`.
  3. **Phase 7 — Items, Loot & Inventory:** Move loot drops, item definitions, bags, and basic equipment out of Phase 4 into a dedicated phase ahead of Persistence.
  4. **Phase 8 — Persistence (`mmo-storage`), Spatial AOI & Load Benchmark** (followed by **Phase 9 — Multi-Zone Handoff**, including cross-zone ship/transport handoff, and **Phase 10+ — Production Realm Evolution**).
- **Rationale:** Moving platforms alter `CharacterState` (transport-relative coords and logout fallback), NavMesh navigation makes cave/obstacle NPC combat solid immediately after static meshes & platforms, and finishing Items/Loot/Inventory before `mmo-storage` lets the initial PostgreSQL schema capture complete character state in one clean pass (consistent with ADR-017).

### ADR-021: Plain-Text `.ron` Zone Manifests (Over BSN / `.toml`) & Tick-Deterministic Transport-Relative Movement
- **Date:** 2026-12-27
- **Status:** Accepted
- **Decision:**
  1. **Zone manifest format (`.ron` via `ron 0.12`, already in `Cargo.lock`):** Use a domain-level plain-text `ZoneManifest` stored at `assets/zones/<zone>/zone.ron` and parsed identically by `mmo-sim`, `mmo-server`, and `mmo-client`.
     - **Why not Bevy Scene Notation (BSN)?** Verified directly in installed `bevy_scene 0.20.1`: external `.bsn` asset files do not exist yet in Bevy `0.20` (only the compile-time `bsn!` Rust proc macro ships today). Furthermore, raw Bevy ECS scene files couple render-only components (`PointLight`, `WorldAssetRoot`) with server-only components (`NpcBrain`, `CombatVitals`), conflicting with our strictly headless `mmo-server` boundary (ADR-001, ADR-019). `bsn!` remains a strong option for client-only UI/visual prefabs later.
     - **Why `.ron` over `.toml`?** Zone manifests contain rich Rust algebraic enums (`TerrainManifest`, `TelegraphManifest`, `TransportPathManifest`, `TransportGeometryManifest`), `Option<f32>` overrides, and compact 3D tuples — all first-class in RON with `Extensions::IMPLICIT_SOME` and zero new transitive crates (`ron 0.12` is already in `Cargo.lock`), matching `docs/ASSET_PIPELINE.md`.
  2. **Tick-deterministic transports & `FixedPreUpdate` physics tree refresh:** Evaluate kinematic moving platforms purely from `(TransportId, tick_f64)` using `f64` modular cycle time driven by `lightyear`'s synchronized `LocalTimeline` (`u32`, ~4.5-year wrap at 30 Hz). Update kinematic transport colliders in `FixedPreUpdate` immediately before `avian3d`'s `PhysicsSchedule` (moved to `FixedPreUpdate`) so `SpatialQuery` in `FixedUpdate` (`SimSet::Step`) always sees exact tick `T` collider poses during both live simulation and `lightyear` rollback replays.
  3. **Transport-relative `CharacterState` & deck-locked client visuals:** Extend `CharacterState` with `standing_on: Option<TransportId>`, `transport_local_pos: Vec3`, and `transport_local_yaw: f32` while keeping world `position`/`yaw` synchronized for combat and spatial queries. `should_rollback_character_state` compares `transport_local_pos` when on the same transport and rolls back immediately on transport mismatch. `lerp_character_state` interpolates transport-local coordinates when both endpoints share a transport (falling back to world interpolation with `standing_on: None` across single-tick boarding/disembarking boundaries), and `mmo-client` renders both local and remote riders directly against the transport's sub-frame `(T - 1 + overstep_fraction)` render pose for zero deck sliding under latency.
- **Constraint:** Characters standing on a moving transport disable idle physics sleep, inherit platform velocity when jumping off, and fall back to their last safe static ground position (or zone spawn) if disconnecting mid-voyage.

### ADR-022: In-Place Character Animations (No Root Motion) for Server-Authoritative Kinematic Movement
- **Date:** 2026-12-30
- **Status:** Accepted
- **Decision:** Standardize all character `.glb` visual assets (starting with `assets/models/characters/UAL1_Standard.glb`) on **in-place animations** (root motion disabled) rather than root-motion (`_RM`) exports, paired with a client-only masked 2-layer `AnimationGraph` (lower-body locomotion + upper-body combat/casting split at `spine_01`).
- **Rationale:**
  1. **Headless server authority & single physics truth (ADR-001, ADR-006, ADR-019):** All character displacement lives in headless `mmo-sim` (`30 Hz` kinematic capsule + `avian3d` spatial queries) with zero `bevy_gltf` or skeletal animation dependencies on `mmo-server`. Driving movement from visual `.glb` root bones would either break the headless/visual asset separation or cause client-server desyncs and rollback jitter.
  2. **Responsive action-combat & transport feel (ADR-018, ADR-021):** Instant omni-directional WASD acceleration, cast-while-moving (`0.65x`), instant cast/ability cancels, and transport-relative deck locking require simulation-driven velocity rather than baked animation root displacement.
  3. **Zero runtime root-stripping complexity:** In-place clips animate strictly around the rig's foot origin `(0, 0, 0)` with zero root-bone drift or loop-wrap snapback, letting `mmo-client` scale playback speed cleanly from `CharacterState.velocity` and blend independent upper-body combat/casting animations seamlessly.
- **Constraint:** All future character `.glb` exports placed in `assets/models/characters/` must disable root motion on the `root` bone; align character fronts to `-Z` (or document rig yaw offset in the client loader when using third-party `+Z`-facing packs like UAL1).
