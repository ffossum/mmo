# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 4 — Core Gameplay Vertical Slice (Single Zone) (see [PLAN.md](./PLAN.md))

## Checklist

### 0. Design & Experimentation Setup (Investigate First)
- [ ] Decide and lock in the core movement & combat style (e.g., Classic WoW tab-targeting vs. aimed action combat, via disposable `exp/...` branch experiments if desired) and record the chosen model in `DECISION_LOG.md`
- [ ] Determine whether `lightyear_avian3d` lag compensation is needed based on the chosen combat model, and flesh out concrete module/component tasks below before implementing

### 1. Identity & Dev Auth Hygiene (`crates/mmo-protocol`, `crates/mmo-server`, `crates/mmo-client`)
- [ ] Gate `DEV_PRIVATE_KEY` behind an explicit dev-only feature/module so production builds cannot accidentally ship a hardcoded signing key (ADR-016)
- [ ] Key active player gameplay state by stable `CharacterId` (in-memory until Phase 5 `mmo-storage`) while preserving `ZoneId` and `OwnershipEpoch` boundaries (ADR-017)

### 2. Core Combat, Stats & Abilities (`crates/mmo-protocol`, `crates/mmo-sim`, `crates/mmo-server`, `crates/mmo-client`)
- [ ] Define replicated combat/vitals components (health, resources, target/aim intent, cooldowns) and server-authoritative ability resolution
- [ ] Add client combat input, visual feedback (cast/swing/hit feedback, health bars, HUD), and automated server-authoritative combat tests

### 3. NPCs & Basic Loot/Inventory (`crates/mmo-server`, `crates/mmo-client`)
- [ ] Implement server-authoritative NPCs (spawning, aggro/combat, leashing, death & respawn)
- [ ] Implement minimal in-memory loot drops and player inventory (cleanly serializable for Phase 5 `mmo-storage`)
- [ ] Add automated NPC aggro/combat/leashing and loot/inventory tests

### 4. Cave & Full-Mesh (`Collider::trimesh`) World Geometry (`crates/mmo-sim`, `crates/mmo-client`)
- [ ] Support static triangle-mesh (`Collider::trimesh`) zone geometry (caves/overhangs and/or heightmap-free mesh landscapes) shared identically between `mmo-sim` and `mmo-client`
- [ ] Add automated `mmo-sim` collision/traversal tests for cave ceilings/overhangs and static-mesh surfaces

### 5. Phase 4 Verification
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] Run `cargo test --workspace` and verify `cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit`
- [ ] Run live 2-client localhost smoke test covering movement, combat against NPCs, loot/inventory, and cave/mesh traversal

## Blockers / Open Questions
- Movement & combat model (tab-targeting vs. aimed action combat) is intentionally open for experimentation in Task 0.1 before committing to combat protocol details.

## Last Session Summary
- Completed and committed **Phase 3 (Tech PoC Milestone)** (`f98b6ff`) plus `set_if_neq` idle change-detection fix (`aa04d26`) and ADR-015/ADR-016 refinements (`ead3e7b`).
- Recorded **ADR-017**: swapped Phase 4 and Phase 5 so the Core Gameplay Vertical Slice runs next on a single Zone Server (locking in combat, NPCs, inventory, and cave/mesh geometry before designing PostgreSQL migrations, Spatial AOI, and the 100-bot benchmark in Phase 5).
- Reset `TASKS.md` for Phase 4; ready to experiment on combat/movement or start Phase 4 tasks.
