# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 4 — Core Combat, NPCs & Static Mesh/Cave Geometry (Single Zone) (see [PLAN.md](./PLAN.md))

## Checklist

### 0. Design & Experimentation Setup (Completed)
- [x] Decide and lock in the core movement & combat style (high-angled free-cursor action combat, V Rising–inspired) and record the decision in `DECISION_LOG.md` (**ADR-018**)
- [x] Evaluate `lightyear_avian3d` lag compensation (deferred to Phase 8 `LinkConditioner` RTT benchmark; current swept 3D projectiles & telegraphs run cleanly over `avian3d::SpatialQuery`)

### 1. Identity & Dev Auth Hygiene (`crates/mmo-protocol`, `crates/mmo-server`, `crates/mmo-client`)
- [ ] Gate `DEV_PRIVATE_KEY` behind an explicit dev-only feature/module so production builds cannot accidentally ship a hardcoded signing key (ADR-016)
- [ ] Key active player gameplay state by stable `CharacterId` (in-memory until Phase 8 `mmo-storage`) while preserving `ZoneId` and `OwnershipEpoch` boundaries (ADR-017)

### 2. Core Combat, Stats & Abilities (`crates/mmo-protocol`, `crates/mmo-sim`, `crates/mmo-server`, `crates/mmo-client`)
- [x] Define replicated combat components (`UnitFaction`, `CombatVitals`, `CastState`, `EnemyTelegraph`, `CombatCooldowns`, `ProjectileState`) and `CombatChannel` messages with server-authoritative aimed skillshots, `0.65x` cast-while-moving slow, and `200 ms` server-side input buffering
- [x] Implement high-angle free-cursor camera (RMB cursor-lock orbit), combat-aware cursor/movement facing, client HUD (unit frames, cast bar, action bar, floating HP bars, popping damage/heal numbers), VFX (projectiles, cleave, AoE bursts, filling enemy telegraphs), and automated combat tests

### 3. NPCs (`crates/mmo-server`, `crates/mmo-client`)
- [x] Implement server-authoritative NPCs (Training Dummy + 5 hostile NPCs including Cave Lurker with 3D LoS aggro, `mmo-sim` physics chasing, dodgeable cone/circle attack telegraphs, leashing/evade, death & respawn)
- [ ] Add automated NPC leash/evade & respawn integration test in `crates/mmo-server/tests/combat.rs`

### 4. Cave & Full-Mesh (`Collider::trimesh`) World Geometry (`crates/mmo-sim`, `crates/mmo-client`)
- [x] Establish Git LFS asset pipeline (`.gitattributes`, `docs/ASSET_PIPELINE.md`, ADR-019) and implement headless `.col.glb` → `avian3d::Collider::trimesh` loader + `WorldGeometrySource` (`ProceduralPoC`, `ProceduralWithMeshes`, `TrimeshOnly`) in `crates/mmo-sim/src/mesh_collider.rs`
- [x] Add automated `mmo-sim` tests covering GLB node transforms/mirrored winding, heightmap-free cave overhang traversal, ceiling jump blocking, multi-level rooftop walking, projectile ceiling collision, and automatic `assets/**/*.col.glb` validation in `crates/mmo-sim/tests/mesh_collider.rs`
- [x] Load prepared Blender cave `.glb` + `.col.glb` pair (`assets/models/props/cave/`) in `mmo-sim`, `mmo-server` (with Cave Lurker NPC), and `mmo-client` (with automatic `CaveRoof` cutaway & indoor cursor raycasting)

### 5. Phase 4 Verification
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets --offline -- -D warnings`
- [ ] Run `cargo test --workspace` and verify `cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit`
- [ ] Run live 2-client localhost smoke test covering movement, combat against NPCs, and cave/mesh traversal

## Blockers / Open Questions
- None.

## Last Session Summary
- Integrated the prepared Blender North Cave asset (`assets/models/props/cave/cave.glb` + `cave.col.glb`, tracked via Git LFS) into `mmo-sim`, `mmo-client`, and `mmo-server` with automatic `CaveRoof` cutaway, multi-hit indoor cursor aiming, and 3D eye-to-eye NPC line-of-sight checks (**31/31 tests passing**, committed at `9d5802f`).
- Updated `PLAN.md`, `TASKS.md`, `DECISION_LOG.md` (**ADR-020**), and architecture docs to move Inventory/Loot to its own phase (Phase 7) and add dedicated phases for Data-Driven Zone Manifests + Moving Platforms (Phase 5) and Headless 3D NavMesh Pathfinding (Phase 6) ahead of Persistence & AOI (Phase 8).
- Remaining Phase 4 work: dev-key gating, `CharacterId` state keying, NPC leash/evade/respawn test, and final Phase 4 verification.
