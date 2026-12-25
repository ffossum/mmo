# Simulation, Physics & Prediction Specification

## 1. Shared Headless Simulation (`mmo-sim`)

Both `mmo-server` and `mmo-client` execute the exact same movement and static collision code from `mmo-sim`:

- **Engine:** Bevy `0.20` (headless subset in `mmo-sim`: `default-features = false, features = ["std"]`) + `avian3d` `0.8` (`default-features = false, features = ["3d", "parry-f32", "default-collider"]`).
- **Minimal `avian3d` Plugin Subset (ADR-012):** Only the spatial-query plugins are registered (`PhysicsSchedulePlugin`, `ColliderHierarchyPlugin`, `ColliderTransformPlugin`, `ColliderBackendPlugin`, `ColliderTreePlugin`, `SpatialQueryPlugin`, `PhysicsTransformPlugin`). Unused dynamic solver, joint, force, narrowphase, broadphase pair-generation, and physics-interpolation plugins remain deactivated until dynamic bodies are explicitly needed.
- **Fixed Timestep:** `Time<Fixed>` locked to **`30 Hz`** (`33.333 ms` per step).
- **No Rendering Coupling:** `mmo-sim` never spawns meshes, materials, cameras, or lights.
- **Portability Without Cross-Platform Bitwise Determinism:** Code stays strictly portable Rust/Bevy (no OS-specific dependencies), but we do **not** chase bitwise floating-point determinism across CPU architectures—tolerant reconciliation smoothing handles tiny `1 ULP` differences gracefully.

- **FixedUpdate Scheduling (ADR-013):** `MmoSimPlugin` configures `(SimSet::Input, SimSet::Step, SimSet::PostStep).chain()` in `FixedUpdate` (see [sim-scheduling-options/option-a-sim-sets.md](./sim-scheduling-options/option-a-sim-sets.md)). `lightyear`/server input systems populate `PendingInput` in `SimSet::Input`, `step_characters_system` runs in `SimSet::Step`, and tick/AOI/visual hooks run in `SimSet::PostStep`. Remote `Interpolated` entities never carry `PendingInput`.

---

## 2. Kinematic Character Controller on `avian3d` `SpatialQuery`

Classic WoW movement feels snappy, responsive, and grounded—not floaty like unconstrained rigid bodies. Characters are simulated with a pure `step_character(...)` function using `avian3d`'s `SpatialQuery::cast_shape` against static world geometry (`GameLayer::WorldStatic`):

- **Cached Capsule Collider:** `Collider::capsule(radius = 0.4, length = 1.0)` (total height `1.8m`, center-to-feet `0.9m`), initialized once via `OnceLock` to avoid per-tick allocations.
- **Idle Character Physics Sleep:** Grounded characters with `velocity == Vec3::ZERO` and neutral input (`move_forward == 0`, `move_right == 0`, `!jump`) skip all spatial queries and only update `yaw`—cutting physics CPU by ~70–80% in crowded capital cities.

### Movement Constants (`mmo-sim::movement`)
| Parameter | Default Value | Notes |
| :--- | :--- | :--- |
| `RUN_SPEED` | `7.0 m/s` | Classic WoW baseline run speed (~7 yd/s) |
| `BACKPEDAL_MULTIPLIER` | `0.65` | Slower backward movement |
| `JUMP_VELOCITY` | `8.0 m/s` | Crisp jump arc |
| `GRAVITY` | `-24.0 m/s²` | Snappy arc without floatiness |
| `MAX_SLOPE_ANGLE` | `45°` | Steeper surfaces slide instead of climbing |
| `STEP_HEIGHT` | `0.45 m` | Smooth step-up over small lips/stairs |
| `SKIN_WIDTH` | `0.02 m` | Shape-cast standoff margin |

### Per-Tick Step Pipeline
1. Sanitize `InputCommand` (finite floats, horizontal vector clamped to unit length).
2. Check idle sleep fast-path.
3. Ground probe via downward capsule cast (skipped while jumping upward).
4. Compute facing-relative wish velocity; apply instant ground response (with backpedal scaling and jump trigger) or airborne gravity + gentle air steering.
5. Run horizontal collide-and-slide (up to 4 iterations) with grounded step-up (`<= 0.45m`).
6. Run vertical motion (airborne landing/ceiling stop) or grounded slope-snap (`<= 0.45m` downhill).

---

## 3. Shared Landscape & PoC Geometry

### Procedural PoC Terrain (`mmo-sim::terrain`)
Both server and client build the exact same landscape from `WorldTerrainConfig::new(seed)`:
- Flat central plaza (`r <= 12m`) smoothly blending into gentle walkable rolling hills (`r >= 22m`), plus deterministic static geometric obstacles (blocking east wall, walkable `0.30m` west step, plaza pillars).
- **Heightfield Layout Constraint (ADR-009):** `WorldTerrainConfig::build_height_grid` enforces `subdivisions_x == subdivisions_z` and iterates outer over `X`, inner over `Z` to match `avian3d 0.8` / `parry3d 0.31`'s column-major `Array2` flattening. Client mesh generation samples `WorldTerrainConfig::sample_height(x, z)` directly so visuals and physics match exactly.

### PoC Client Visuals & Camera (`mmo-client`)
- **Characters:** Colored capsule mesh matching the `0.4m` radius / `1.0m` cylinder collider + front facing visor/box so `yaw` is immediately legible.
- **Classic WoW–Style Camera:** Third-person orbit camera with scroll zoom; RMB drag rotates camera + character `yaw`; LMB drag orbits camera independently; WASD + Space for movement and jumping.

---

## 4. Prediction, Rollback Reconciliation & Remote Interpolation (`lightyear 0.31`)

`lightyear 0.31` drives all client-side prediction, rollback reconciliation, and remote interpolation directly over `mmo-sim`'s `CharacterState` component:

```mermaid
flowchart LR
    IN["Client Input Sampling\n(lightyear InputPlugin)"] --> PRED["Local FixedUpdate\n(step_character on Predicted)"]
    SNAP["Server Confirmed Snapshot\n(lightyear Replication)"] --> CHK{"Compare Confirmed\nvs Predicted History"}
    CHK -- "Within tolerance" --> OK["Continue Smoothly"]
    CHK -- "Diverged" --> RB["lightyear Rollback:\nRewind & Re-Run FixedUpdate"]
    RB --> CORR["Visual Correction Smoothing\n(Exponential Decay to Logical Pos)"]
```

- **Local Player (`Predicted`):** Runs `step_character` immediately in `FixedUpdate` for zero-latency feel. When a confirmed server snapshot diverges beyond tolerance (e.g., packet loss or server override), `lightyear` rewinds `CharacterState` to the confirmed tick, replays buffered inputs through `FixedUpdate`, and blends the visual mesh offset smoothly over ~100ms (`Correction`) so small adjustments never snap harshly.
- **Remote Players (`Interpolated`):** `lightyear` buffers confirmed snapshots (~100ms render delay) and smoothly interpolates position and yaw between snapshots without running local physics on remote entities.

---

## 5. Verification Strategy
- **Headless Physics Suite (`mmo-sim`):** Automated tests verify heightfield landing, blocking wall stopping, low ledge step-up, jumping arc & landing, walkable terrain slope traversal, and idle physics sleep.
- **Simulated Network Tests (`lightyear` `LinkConditioner`):** Automated integration tests under 100ms RTT ± 20ms jitter + 5% packet loss verify prediction convergence and smooth remote interpolation.
- **Client Debug HUD (`F3`):** Toggle showing RTT, tick offset, rollback/correction stats, and optional server confirmed ghost marker.
