# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 3 — Playable 3D Geometric Client (PoC Milestone Complete) (see [PLAN.md](./PLAN.md))

## Checklist

### 1. Procedural 3D Terrain & Obstacle Rendering (`crates/mmo-client/src/world.rs`)
- [ ] Generate procedural 3D terrain `Mesh` directly from `WorldTerrainConfig::sample_height(x, z)` with vertex coloring by elevation/slope and flat lighting/directional sun so hills and central plaza are visually clear
- [ ] Spawn geometric cuboid meshes matching `WorldTerrainConfig::static_obstacles()` (blocking wall, low walkable step, plaza pillars)
- [ ] Add ambient + directional lighting and sky clear color

### 2. Geometric Characters & Smooth Visuals (`crates/mmo-client/src/characters.rs`)
- [ ] Attach colored capsule mesh (`radius = 0.4`, `cylinder_length = 1.0`) + front facing visor/box to both `Predicted` local player and `Interpolated` remote players based on replicated `PlayerAppearance`
- [ ] Smooth local `Predicted` visual position/yaw (exponential visual error decay on rollback corrections + frame interpolation between 30 Hz fixed ticks so 60–120 FPS rendering is silky smooth)
- [ ] Ensure remote `Interpolated` players render smoothly from `lightyear`'s `Interpolated` `CharacterState`

### 3. Classic WoW–Style Third-Person Camera & Input (`crates/mmo-client/src/camera.rs`, `crates/mmo-client/src/input.rs`)
- [ ] Implement third-person orbit camera following the local player with scroll-wheel zoom
- [ ] Support Classic WoW mouse controls: RMB drag rotates camera + character `yaw`, LMB drag orbits camera independently around the character
- [ ] Map `W`/`A`/`S`/`D` (plus `Q`/`E` strafe) and `Space` jump into `DesiredInput` cleanly (handling edge-triggered jump across frames into 30 Hz fixed ticks)

### 4. Debug HUD (`crates/mmo-client/src/hud.rs`)
- [ ] Add `F3`-toggleable Bevy UI overlay showing connection status, RTT, local/remote entity counts, player position/grounded state, and optional confirmed-state wireframe/ghost indicator

### 5. Phase 3 Verification
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] Run `cargo test --workspace` and verify `cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit`
- [ ] Smoke test: launch `cargo run -p mmo-server` + 2 `cargo run -p mmo-client` instances (with distinct `MMO_CLIENT_ID`s) and verify smooth geometric movement, jumping, hill traversal, and mutual visibility

## Blockers / Open Questions
- None.

## Last Session Summary
- Completed **Phase 2**: integrated `lightyear 0.31.0` across `mmo-protocol`, headless `mmo-server`, and `mmo-client` (with `MmoProtocolPlugin`, `MmoServerPlugin`, and `MmoClientNetPlugin`), removing the superseded custom `JsonCodec` and sharing `CharacterState` / `NetEntityId` / `PlayerAppearance` from `mmo-protocol`.
- Verified all Phase 2 Definition of Done checks: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), `cargo test --workspace` (`3/3` `mmo-protocol`, `6/6` `mmo-sim`, `2/2` `mmo-server` localhost 2-client replication and 100 ms RTT ± 20 ms jitter + 5% loss `LinkConditioner` reconciliation tests), and `cargo tree -p mmo-server` excludes `bevy_render` and `bevy_winit`.
- Recorded **ADR-014** in `DECISION_LOG.md` documenting required headless `StatesPlugin`, client `PredictionManager` opt-in resource, and `mmo-protocol` client/server feature split.
