# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 4 — Storage Trait (`mmo-storage`), SQLite Persistence & Dynamic Priority AOI (see [PLAN.md](./PLAN.md))

## Checklist

### 1. Storage Crate (`crates/mmo-storage`)
- [ ] Add `crates/mmo-storage` to root `Cargo.toml` workspace members (with `async-trait`, `sqlx` SQLite or `rusqlite` — evaluate cleanest maintainable async SQLite driver with zero unnecessary bloat)
- [ ] Define `CharacterRecord`, `CharacterSaveState`, `NewCharacter`, `StorageError`, and `CharacterRepository` async trait with `OwnershipEpoch` fencing in `crates/mmo-storage/src/lib.rs`
- [ ] Implement `InMemoryStore` in `crates/mmo-storage/src/memory.rs`
- [ ] Implement `SqliteStore` with embedded schema migrations and conditional `WHERE id = ? AND ownership_epoch = ?` fencing in `crates/mmo-storage/src/sqlite.rs`
- [ ] Add CRUD + `OwnershipEpoch` stale-write rejection tests against both `InMemoryStore` and `SqliteStore` in `crates/mmo-storage/tests/storage.rs`

### 2. Non-Blocking Server Persistence Integration (`crates/mmo-server`)
- [ ] Bridge `CharacterRepository` into `mmo-server` via background async worker + bounded channels (never blocking the 30 Hz `FixedUpdate` loop)
- [ ] Load/restore character position & yaw on connect (by `CharacterId` / display name), checkpoint dirty characters periodically, and flush on disconnect / graceful shutdown
- [ ] Add automated reconnect persistence test in `crates/mmo-server/tests/` verifying position survives disconnect → reconnect

### 3. 2D Spatial Grid & Dynamic Priority AOI (`crates/mmo-server/src/aoi.rs`)
- [ ] Implement 2D uniform spatial grid (`32m` cells) with `96m` enter / `112m` exit hysteresis driving `lightyear` per-client entity visibility
- [ ] Implement distance/movement/idle priority tiers and per-client visible cap (ADR-011: crowded capital cities without layering)
- [ ] Add automated AOI enter/exit culling integration test in `crates/mmo-server/tests/`

### 4. Headless 100+ Bot Load Harness
- [ ] Add headless bot load-test harness (mix of moving and idle grounded city characters) verifying server p95 fixed-tick duration stays `< 16 ms` with 100 concurrent simulated clients

### 5. Phase 4 Verification
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] Run `cargo test --workspace` and verify `cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit`

## Blockers / Open Questions
- None.

## Last Session Summary
- Completed **Phase 3 (Tech PoC Milestone)**: built the full 3D geometric Bevy client (`world.rs`, `characters.rs`, `camera.rs`, `input.rs`, `hud.rs`, `net.rs`) with procedural terrain matching `avian3d`, capsule characters with facing visors, Classic WoW camera/controls, frame interpolation + rollback visual smoothing, `F3`/`F4` debug HUD, deferred connect past shader compilation, 15 s Netcode timeout, and manual `R` reconnect.
- Fixed obstacle spawn overlap with a 12-slot circular spawn ring (`WorldTerrainConfig::spawn_point_for_slot` + clearance test) and decoupled headless server I/O polling (`4 ms`) from the 30 Hz `FixedUpdate` + `ReplicationMetadata` cadence (dropping localhost RTT from ~30 ms to ~10–15 ms).
- Verified all automated checks (`cargo fmt`, `cargo clippy -- -D warnings`, `13/13` tests, strictly headless `mmo-server`) and live 2-client macOS smoke test; recorded engineering priority rules in `AGENTS.md` and primed `TASKS.md` for Phase 4.
