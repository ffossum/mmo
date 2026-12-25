# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 2 — `lightyear 0.31` Networking, Shared Protocol & Headless Integration (see [PLAN.md](./PLAN.md))

## Checklist

### 1. `MmoSimPlugin` Scheduling (Pre-Wiring)
- [x] Adopted Option A (`SimSet::Input` → `SimSet::Step` → `SimSet::PostStep`, ADR-013) in `crates/mmo-sim/src/lib.rs` with unit test verification in `crates/mmo-sim/tests/simulation.rs`

### 2. Workspace & `lightyear 0.31` Setup
- [ ] Add `lightyear 0.31` (with exact minimal headless features for server/protocol and client features for `mmo-client`) to root `Cargo.toml` and fetch dependencies
- [ ] Verify `cargo tree -p mmo-server` still excludes `bevy_render` and `bevy_winit` after adding `lightyear`

### 3. Shared Protocol (`crates/mmo-protocol`)
- [ ] Update `crates/mmo-protocol` to register `lightyear` `ProtocolPlugin` (channels, `InputCommand` inputs, `NetEntityId`, `PlayerAppearance`, `CharacterState` prediction/interpolation registration)
- [ ] Remove superseded custom `JsonCodec` framing code from `crates/mmo-protocol/src/codec.rs` (keeping clean domain IDs and message types)

### 4. Headless Server & Client Networking (`crates/mmo-server`, `crates/mmo-client`)
- [ ] Wire `lightyear` server plugins into `crates/mmo-server/src/main.rs` (and modular `crates/mmo-server/src/net.rs`) to accept connections, spawn authoritative players on `WorldTerrainConfig`, step via `mmo-sim::step_character`, and replicate state
- [ ] Wire `lightyear` client plugins into `crates/mmo-client` (headless-testable client networking module) with `Predicted` local player + `Correction` smoothing and `Interpolated` remote players

### 5. Phase 2 Verification
- [ ] Add localhost automated integration tests verifying 2-client connect/move/jump replication and `LinkConditioner` (100 ms RTT ± 20 ms jitter + 5% loss) prediction convergence & reconciliation
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] Run `cargo test --workspace` and verify `cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit`

## Blockers / Open Questions
- None. Ready to add `lightyear 0.31` and start Phase 2 implementation.

## Last Session Summary
- Refined architecture after critical review (ADR-010 through ADR-012): adopted `lightyear 0.31` for Client ↔ Zone networking/CSP/reconciliation/interpolation/AOI, locked no cross-border combat + no zone layering (with 6-lever crowded capital city strategy), and documented deferred `MmoSimPlugin` scheduling options in `docs/sim-scheduling-options/`.
- Optimized `crates/mmo-sim`: stripped unused `avian3d` dynamic solver/joint/narrowphase/force/mass/interpolation plugins down to the 7-plugin spatial-query subset, cached the character capsule `Collider` via `OnceLock`, added idle grounded physics sleep, and replaced the cross-world determinism test with an idle-sleep test.
- Updated `AGENTS.md`, `PLAN.md`, `TASKS.md`, `DECISION_LOG.md`, and `docs/*.md` to stay 100% consistent and ready for Phase 2 (`lightyear 0.31` integration).
