# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 4 — Core Gameplay Vertical Slice (Single Zone) (see [PLAN.md](./PLAN.md))

## Checklist

### 0. Design & Experimentation Setup (Completed)
- [x] Decide and lock in the core movement & combat style (high-angled free-cursor action combat, V Rising–inspired) and record the decision in `DECISION_LOG.md` (**ADR-018**)
- [x] Evaluate `lightyear_avian3d` lag compensation (deferred until real internet-RTT testing; current swept 3D projectiles & telegraphs run cleanly over `avian3d::SpatialQuery`)

### 1. Identity & Dev Auth Hygiene (`crates/mmo-protocol`, `crates/mmo-server`, `crates/mmo-client`)
- [ ] Gate `DEV_PRIVATE_KEY` behind an explicit dev-only feature/module so production builds cannot accidentally ship a hardcoded signing key (ADR-016)
- [ ] Key active player gameplay state by stable `CharacterId` (in-memory until Phase 5 `mmo-storage`) while preserving `ZoneId` and `OwnershipEpoch` boundaries (ADR-017)

### 2. Core Combat, Stats & Abilities (`crates/mmo-protocol`, `crates/mmo-sim`, `crates/mmo-server`, `crates/mmo-client`)
- [x] Define replicated combat components (`UnitFaction`, `CombatVitals`, `CastState`, `EnemyTelegraph`, `CombatCooldowns`, `ProjectileState`) and `CombatChannel` messages with server-authoritative aimed skillshots, `0.65x` cast-while-moving slow, and `200 ms` server-side input buffering
- [x] Implement high-angle free-cursor camera (RMB cursor-lock orbit), combat-aware cursor/movement facing, client HUD (unit frames, cast bar, action bar, floating HP bars, popping damage/heal numbers), VFX (projectiles, cleave, AoE bursts, filling enemy telegraphs), and automated combat tests

### 3. NPCs & Basic Loot/Inventory (`crates/mmo-server`, `crates/mmo-client`)
- [x] Implement server-authoritative NPCs (Training Dummy + 4 hostile NPCs with aggro, `mmo-sim` physics chasing, dodgeable cone/circle attack telegraphs, `26 m` leashing/evade, death & respawn)
- [ ] Implement minimal in-memory loot drops and player inventory (cleanly serializable for Phase 5 `mmo-storage`)
- [ ] Add automated loot/inventory and NPC aggro/leash integration tests

### 4. Cave & Full-Mesh (`Collider::trimesh`) World Geometry (`crates/mmo-sim`, `crates/mmo-client`)
- [x] Establish Git LFS asset pipeline (`.gitattributes`, `docs/ASSET_PIPELINE.md`, ADR-019) and implement headless `.col.glb` → `avian3d::Collider::trimesh` loader + `WorldGeometrySource` (`ProceduralPoC`, `ProceduralWithMeshes`, `TrimeshOnly`) in `crates/mmo-sim/src/mesh_collider.rs`
- [x] Add automated `mmo-sim` tests covering GLB node transforms/mirrored winding, heightmap-free cave overhang traversal, ceiling jump blocking, multi-level rooftop walking, projectile ceiling collision, and automatic `assets/**/*.col.glb` validation in `crates/mmo-sim/tests/mesh_collider.rs`
- [ ] Load a prepared Blender zone `.glb` + `.col.glb` pair in `mmo-client` & `mmo-server` once first zone art asset is exported

### 5. Phase 4 Verification
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets --offline -- -D warnings`
- [ ] Run `cargo test --workspace` and verify `cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit`
- [ ] Run live 2-client localhost smoke test covering movement, combat against NPCs, loot/inventory, and cave/mesh traversal

## Blockers / Open Questions
- None.

## Last Session Summary
- Locked in **ADR-018** (high-angled free-cursor action combat & movement) and **ADR-019** (external `.blend` source art, Git LFS prepared `.glb`s via `.gitattributes`, `docs/ASSET_PIPELINE.md`, and pure-Rust headless `gltf` → `avian3d::Collider::trimesh` loader in `mmo-sim`).
- Implemented `crates/mmo-sim/src/mesh_collider.rs` (`load_glb_collision_mesh`, `parse_glb_collision_mesh`, `WorldGeometrySource::TrimeshOnly`) with automated tests verifying heightmap-free caves, overhangs, rooftop walking, ceiling jump/projectile blocking, and `assets/**/*.col.glb` validation.
- Remaining Phase 4 work: dev-key gating & `CharacterId` state keying, in-memory loot/inventory, and wiring the first exported Blender zone `.glb` + `.col.glb` into `mmo-client` & `mmo-server`.
