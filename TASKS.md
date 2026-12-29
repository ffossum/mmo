# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 5 — Data-Driven Zone Manifests & Moving Platforms (Elevators & Ships) (see [PLAN.md](./PLAN.md))

## Checklist

### 1. Data-Driven Zone Manifests (`assets/zones/`, `crates/mmo-sim`, `crates/mmo-server`, `crates/mmo-client`)
- [ ] Investigate manifest format (`.ron` vs. `.toml`) and define shared plain-text zone manifest schema (terrain mode, static `.glb`/`.col.glb` props, client lights, NPC spawns, moving platform routes)
- [ ] Migrate PoC zone layout (North Cave prop, plaza obstacles, interior light, NPC spawn table) out of hardcoded Rust into `assets/zones/zone_01/` loaded identically by `mmo-sim`, `mmo-server`, and `mmo-client`

### 2. Tick-Deterministic Moving Platforms & Transport-Relative Protocol (`crates/mmo-protocol`, `crates/mmo-sim`)
- [ ] Design `TransportId` and tick-deterministic kinematic path evaluation (`(TransportId, SimTick) -> Transform`) supporting cyclic vertical elevators/lifts and multi-waypoint looping ships (with dock dwell pauses)
- [ ] Extend `CharacterState` and `lerp_character_state` in `mmo-protocol` with transport-relative coordinates (`standing_on: Option<TransportId>` + local position/yaw) so remote interpolation and CSP rollbacks stay rock-solid on moving decks under latency
- [ ] Update `step_character` in `mmo-sim` for kinematic platform carry, boarding/disembarking transitions, jumping off moving platforms, and disabling idle-sleep while standing on a moving platform

### 3. Client Visuals, Aiming & Demo Transports (`crates/mmo-client`, `crates/mmo-server`)
- [ ] Render moving platform visuals (geometric PoC or prepared `.glb` + `.col.glb` elevator & ship) synchronized to deterministic sim ticks with smooth `overstep_fraction` frame interpolation
- [ ] Verify camera tracking, high-angle cursor raycasting, ground AoE clamping, and projectile/combat interactions while riding moving elevators and ships

### 4. Phase 5 Verification & Tests
- [ ] Add `mmo-sim` tests covering deterministic platform pose evaluation, riding carry, boarding/disembarking, jumping off moving platforms, and multi-deck collision
- [ ] Add `mmo-server` `LinkConditioner` integration test verifying two clients riding a moving ship converge cleanly without deck sliding or rubberbanding
- [ ] Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo tree -p mmo-server` headless check
- [ ] Run live 2-client localhost smoke test riding both an elevator and a moving ship together

## Blockers / Open Questions
- Investigate exact zone manifest format (`.ron` vs. `.toml`) and transport-relative `CharacterState` rollback epsilon when Phase 5 starts.

## Last Session Summary
- Closed **Phase 4** in `PLAN.md` after completing `dev-auth` key gating (`mmo_protocol::dev_auth::DEV_PRIVATE_KEY` + `MMO_NETCODE_KEY_HEX`), `CharacterId`-keyed `InMemoryCharacterRegistry` with monotonic `OwnershipEpoch` fencing, NPC leash/evade/respawn and reconnect integration tests (**35/35 workspace tests passing**), and live 2-client smoke verification.
- Reset `TASKS.md` for **Phase 5 — Data-Driven Zone Manifests & Moving Platforms (Elevators & Ships)**.
