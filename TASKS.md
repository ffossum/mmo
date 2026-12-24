# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 1 — Cargo Workspace, Protocol Core & Shared `avian3d` Simulation (see [PLAN.md](./PLAN.md))

## Checklist

### 1. Cargo Workspace Scaffolding
- [ ] Create root `Cargo.toml` workspace manifest with shared dependency definitions (`bevy 0.20`, `avian3d 0.8`, `quinn 0.11`, `serde`, `serde_json`, `tokio`, `tracing`, `thiserror`)
- [ ] Create `.gitignore` for Rust/Cargo artifacts, local SQLite DB files, and IDE files
- [ ] Verify dependency resolution and exact compatible feature flags for `bevy` (headless subset vs client) and `avian3d` via `cargo check`

### 2. Protocol Crate (`crates/mmo-protocol`)
- [ ] Create `crates/mmo-protocol/Cargo.toml` (pure data + `serde` + `serde_json` + `thiserror`; no Bevy/quinn/DB deps)
- [ ] Implement core domain IDs in `crates/mmo-protocol/src/ids.rs` (`EntityId`, `ZoneId`, `SessionId`, `CharacterId`, `OwnershipEpoch`, `Tick`)
- [ ] Implement `Codec` trait and `JsonCodec` in `crates/mmo-protocol/src/codec.rs`
- [ ] Implement PoC message enums in `crates/mmo-protocol/src/messages.rs` (`ControlClientMsg`, `ControlServerMsg`, `InputCommand`, `InputBundle`, `WorldSnapshot`, `EntitySnapshot`)
- [ ] Add unit tests in `crates/mmo-protocol/src/lib.rs` (or `tests/`) verifying JSON round-trip and tagged schema stability

### 3. Shared Simulation Crate (`crates/mmo-sim`)
- [ ] Create `crates/mmo-sim/Cargo.toml` depending only on headless `bevy` subset, `avian3d`, and `mmo-protocol`
- [ ] Implement deterministic terrain generator & shared obstacle layout in `crates/mmo-sim/src/terrain.rs` (`WorldSeed` -> height grid, `avian3d` heightfield & cuboid colliders)
- [ ] Implement `CharacterState`, movement constants, and pure/deterministic `step_character` kinematic capsule controller (`avian3d` `SpatialQuery` collide-and-slide, ground check, slope limit, jumping, gravity) in `crates/mmo-sim/src/movement.rs`
- [ ] Expose `MmoSimPlugin` (30 Hz `FixedUpdate` setup + `avian3d` integration) in `crates/mmo-sim/src/lib.rs`
- [ ] Add unit/integration tests in `crates/mmo-sim/tests/simulation.rs` verifying determinism across two headless worlds, terrain landing, walkable slopes vs steep walls, and jumping

### 4. Stub Server & Client Binaries
- [ ] Create `crates/mmo-server/Cargo.toml` and minimal `crates/mmo-server/src/main.rs` booting headless `MmoSimPlugin`
- [ ] Create `crates/mmo-client/Cargo.toml` and minimal `crates/mmo-client/src/main.rs` linking `mmo-sim`
- [ ] Verify headless server dependency hygiene (`cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit`)

### 5. Phase 1 Verification
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] Run `cargo test --workspace` and verify all Phase 1 Definition of Done checks pass

## Blockers / Open Questions
- Verify exact `avian3d 0.8` + `bevy 0.20` minimal headless feature flags on first `cargo check` (sandbox has no network; Cargo dependency download will require unsandboxed `cargo fetch` / `cargo check` when starting Phase 1).

## Last Session Summary
- Completed **Phase 0**: finalized all architectural decisions with the user (Option 3 Distributed Zones, native desktop clients, QUIC/`quinn` + swappable `JsonCodec`, server-authoritative `avian3d` with CSP/reconciliation/interpolation, storage trait SQLite → PostgreSQL).
- Authored full goal technical architecture docs under `docs/` (`ARCHITECTURE.md`, `NETWORK_PROTOCOL.md`, `SIMULATION_AND_PHYSICS.md`, `PERSISTENCE_AND_SERVICES.md`) and archived the 4-option topology comparison in `docs/topology-options/`.
- Initialized multi-agent governance files (`AGENTS.md`, `PLAN.md`, `TASKS.md`, `DECISION_LOG.md`) and primed `TASKS.md` for Phase 1.
