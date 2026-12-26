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
- [ ] Support static triangle-mesh (`Collider::trimesh`) zone geometry (caves/overhangs and/or heightmap-free mesh landscapes) shared identically between `mmo-sim` and `mmo-client`
- [ ] Add automated `mmo-sim` collision/traversal tests for cave ceilings/overhangs and static-mesh surfaces

### 5. Phase 4 Verification
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets --offline -- -D warnings`
- [ ] Run `cargo test --workspace` and verify `cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit`
- [ ] Run live 2-client localhost smoke test covering movement, combat against NPCs, loot/inventory, and cave/mesh traversal

## Blockers / Open Questions
- None.

## Last Session Summary
- Prototyped both Classic WoW tab-targeting and crosshair/free-cursor action combat, locked in the **high-angled free-cursor action combat & movement model (ADR-018)**, fast-forward merged into `main` (`afcab95`), and deleted the temporary `exp/*` branches.
- Implemented server-authoritative aimed skillshots (cleave cone, swept 3D projectiles, ground AoEs with live mid-cast steering), `200 ms` server-side input buffering, omni-directional `WASD` + `0.65x` cast movement slow, combat-aware cursor/camera/movement facing, RMB cursor-lock camera orbit, dodgeable enemy cone/circle telegraphs, and world-space floating HP bars & damage numbers.
- Verified cleanly on `main`: `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), headless `mmo-server`, and **24/24** workspace tests passing. Remaining Phase 4 work: dev-key gating & `CharacterId` state keying, in-memory loot/inventory, and `Collider::trimesh` cave/mesh geometry.
