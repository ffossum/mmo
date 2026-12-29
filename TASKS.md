# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 6 — Headless 3D NavMesh Pathfinding & NPC Navigation (see [PLAN.md](./PLAN.md))

## Checklist

### 1. Headless 3D NavMesh Architecture & Crate Evaluation (`crates/mmo-server`, `crates/mmo-sim`)
- [ ] Evaluate pure-Rust headless 3D NavMesh crates compatible with Bevy `0.20` + `avian3d 0.8` (zero `bevy_render` / `bevy_winit` / `bevy_gltf` deps) and record the choice in `DECISION_LOG.md`
- [ ] Extract unified static collision triangle soup from `ZoneManifest` (`WorldTerrainConfig` heightfield + `static_obstacles` + `.col.glb` `static_props`, explicitly excluding `GameLayer::MovingPlatform`) and build/load the headless 3D NavMesh at zone startup

### 2. Multi-Waypoint 3D NPC Pathfinding & Evade Routing (`crates/mmo-server/src/npcs.rs`)
- [ ] Replace straight-line NPC chase and evade steering with 3D NavMesh pathfinding (`find_path` + throttled repathing + waypoint following) that routes cleanly around plaza walls, pillars, and through the North Cave entrance
- [ ] Add reliable unreachable-target detection (e.g., player standing on cave roof, Overlook Deck, or aboard a moving transport) with clean evade-home fallback

### 3. Phase 6 Verification & Tests
- [ ] Add automated headless navigation tests verifying NavMesh generation from `zone_01/zone.ron`, NPC chasing around plaza obstacles, routing into/out of the North Cave, unreachable-target evade fallback, and clean pathing home
- [ ] Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `--no-default-features` builds, and `cargo tree -p mmo-server` headless check

## Blockers / Open Questions
- Evaluate headless 3D NavMesh crate options (e.g., `rerecast` / `landmass` / `polyanya` / `oxidized_navigation` compatibility with Bevy `0.20` without render deps) when Phase 6 starts.

## Last Session Summary
- Closed **Phase 5** in `PLAN.md` after evaluating BSN vs. `.ron`/`.toml` (ADR-021), migrating Zone 01 into `assets/zones/zone_01/zone.ron`, implementing tick-deterministic moving platforms (`Plaza Lift` + multi-deck `Stormwind Ferry`) with transport-relative `CharacterState`/rollback/interpolation and deck-locked client visuals, tightening safe-logout fallback to static grounded positions only (`!state.grounded || state.standing_on.is_some()`), and verifying **45/45 workspace tests** + live 2-client smoke test.
- Reset `TASKS.md` for **Phase 6 — Headless 3D NavMesh Pathfinding & NPC Navigation**.
