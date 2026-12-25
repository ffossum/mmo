# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 4 — Persistence (`mmo-storage`) & Spatial Interest Management (AOI) (see [PLAN.md](./PLAN.md))

## Checklist

### 1. Storage Crate (`crates/mmo-storage`)
- [ ] Add `crates/mmo-storage` to root `Cargo.toml` workspace members (`sqlx` with `postgres` + `runtime-tokio` + `migrate`, `tokio`, `thiserror`) and add local dev `docker-compose.yml` for PostgreSQL
- [ ] Define `AccountId`, `AccountRecord`, `CharacterRecord`, `CharacterSaveState`, `NewCharacter`, `StorageError`, and `CharacterRepository` async trait with `OwnershipEpoch` fencing (keyed by `CharacterId`, not display name) in `crates/mmo-storage/src/lib.rs`
- [ ] Implement `InMemoryStore` in `crates/mmo-storage/src/memory.rs`
- [ ] Implement `PostgresStore` with embedded PostgreSQL migrations (`accounts` + `characters` tables in `crates/mmo-storage/migrations/`) and conditional `WHERE id = $1 AND ownership_epoch = $2` fencing in `crates/mmo-storage/src/postgres.rs`
- [ ] Add CRUD + `OwnershipEpoch` stale-write rejection tests against `InMemoryStore` and `PostgresStore` (when `DATABASE_URL` is set) in `crates/mmo-storage/tests/storage.rs`

### 2. Non-Blocking Server Persistence & Dev Auth Hygiene (`crates/mmo-protocol`, `crates/mmo-server`, `crates/mmo-client`)
- [ ] Gate `DEV_PRIVATE_KEY` behind an explicit dev-only feature/module so production builds cannot accidentally ship a hardcoded signing key (ADR-016)
- [ ] Bridge `CharacterRepository` into `mmo-server` via a background `tokio` worker + bounded channels (never blocking the 30 Hz `FixedUpdate` loop); use `PostgresStore` when `DATABASE_URL` is set and fall back cleanly to `InMemoryStore` otherwise
- [ ] Load/restore character position & yaw on connect keyed by `CharacterId`, checkpoint dirty characters periodically, and flush on disconnect / graceful shutdown
- [ ] Add automated reconnect persistence test in `crates/mmo-server/tests/` verifying position survives disconnect → reconnect

### 3. Spatial Interest Management / AOI (`crates/mmo-server`)
- [ ] Investigate `lightyear 0.31` / `bevy_replicon 0.45` native per-client visibility APIs (`ClientVisibility` / replication scoping) and record the concrete grid, hysteresis, and visible-cap design here before implementing
- [ ] Implement spatial AOI + per-client visible-entity cap driving `lightyear`/`bevy_replicon` visibility (working together with `set_if_neq` idle suppression from `mmo-sim`)
- [ ] Add automated AOI enter/exit culling integration test in `crates/mmo-server/tests/`

### 4. Headless 100+ Bot Load Harness
- [ ] Add headless bot load-test harness (mix of moving and idle grounded city characters) verifying server p95 fixed-tick duration stays `< 16 ms` with 100 concurrent simulated clients

### 5. Phase 4 Verification
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] Run `cargo test --workspace` and verify `cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit`

## Blockers / Open Questions
- None. (Concrete AOI grid parameters and `bevy_replicon` `ClientVisibility` mechanics will be investigated in Task 3.1 when Phase 4 begins.)

## Last Session Summary
- Completed and committed **Phase 3 (Tech PoC Milestone)** (`f98b6ff`): 3D geometric Bevy client, Classic WoW camera/controls, debug HUD, 12-slot spawn ring, 15 s Netcode timeout + deferred connect, and decoupled `4 ms` server I/O polling.
- Fixed idle `Changed<CharacterState>` mutation in `crates/mmo-sim/src/lib.rs` via `set_if_neq` (with regression assertion in `crates/mmo-sim/tests/simulation.rs`) so idle sleeping characters trigger zero replication mutations.
- Recorded **ADR-015** (skip SQLite; `InMemoryStore` + `PostgresStore`) and **ADR-016** (gameplay slice before multi-zone handoff, high-level `PLAN.md`, `accounts`+`characters` keyed by `CharacterId`, dev-gated auth key, zone-local `f32` + cave/full-mesh landscape support, single TBD real-time broker [Valkey or NATS], Netcode/UDP vs. TBD out-of-band API) and updated all docs accordingly.
