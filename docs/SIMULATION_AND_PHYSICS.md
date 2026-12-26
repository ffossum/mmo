# Simulation, Physics & Prediction Specification

## 1. Shared Headless Simulation (`mmo-sim`)

Both `mmo-server` and `mmo-client` execute the exact same movement and static collision code from `mmo-sim`:

- **Engine:** Bevy `0.20` (headless subset in `mmo-sim`: `default-features = false, features = ["std"]`) + `avian3d` `0.8` (`default-features = false, features = ["3d", "parry-f32", "default-collider"]`).
- **Minimal `avian3d` Plugin Subset (ADR-012):** Only the 7 spatial-query plugins are registered (`PhysicsSchedulePlugin`, `ColliderHierarchyPlugin`, `ColliderTransformPlugin`, `ColliderBackendPlugin`, `ColliderTreePlugin`, `SpatialQueryPlugin`, `PhysicsTransformPlugin`), with `ColliderTreeSystems` anchored into `PhysicsStepSystems::BroadPhase` / `Solver`. Unused dynamic solver, joint, force, narrowphase, broadphase pair-generation, and physics-interpolation plugins remain deactivated until dynamic bodies are explicitly needed.
- **Fixed Timestep & Scheduling (ADR-013):** `Time<Fixed>` locked to **`30 Hz`** (`sim_tick_duration()`). `MmoSimPlugin` configures `(SimSet::Input, SimSet::Step, SimSet::PostStep).chain()` in `FixedUpdate`: input systems populate `PendingInput` in `SimSet::Input`, `step_characters_system` runs in `SimSet::Step`, and tick/AOI/visual hooks run in `SimSet::PostStep`. Remote `Interpolated` entities never carry `PendingInput`.
- **Zone-Local `f32` Coordinates (ADR-016):** Every entity position is zone-local (`(ZoneId, Vec3)`). Keeping each zone centered near its own origin preserves sub-millimeter `f32` precision across multi-kilometer zones without requiring `f64` physics.
- **No Rendering Coupling & Pragmatic Portability:** `mmo-sim` never pulls in rendering/windowing crates or OS-specific APIs. We do **not** pursue cross-platform bitwise floating-point determinism—tolerant reconciliation smoothing handles tiny `1 ULP` differences gracefully.

---

## 2. Kinematic Character Controller on `avian3d` `SpatialQuery`

Characters are simulated with a pure `step_character(...)` function using `avian3d`'s `SpatialQuery::cast_shape` against static world geometry (`GameLayer::WorldStatic`):

- **Cached Capsule Collider:** `Collider::capsule(radius = 0.4, length = 1.0)` (total height `1.8m`, center-to-feet `0.9m`), initialized once via `OnceLock` to avoid per-tick allocations.
- **Idle Character Physics Sleep & Change-Detection Hygiene:** Grounded characters with `velocity == Vec3::ZERO` and neutral input (`move_forward == 0`, `move_right == 0`, `!jump`) skip all spatial queries and only update `yaw`. `step_characters_system` writes state via `state.set_if_neq(next)` so sleeping characters trigger **zero** `Changed<CharacterState>` events and transmit **zero** network mutation updates.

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

## 3. World Geometry: PoC Procedural Landscape → Full-Mesh & Cave-Capable Zones

### PoC Terrain (`mmo-sim::terrain::WorldTerrainConfig`)
For the initial tech PoC, both server and client construct the same procedural landscape from `WorldTerrainConfig::new(seed)`:
- Flat central plaza (`r <= 12m`) with a 12-slot obstacle-free circular spawn ring (`r = 3.0m`) blending into gentle walkable hills, plus deterministic cuboid obstacles.
- **Heightfield Layout Constraint (ADR-009):** `WorldTerrainConfig::build_height_grid` enforces `subdivisions_x == subdivisions_z` and iterates outer over `X`, inner over `Z` to match `avian3d 0.8` / `parry3d 0.31`'s column-major `Array2` flattening.

### Production Zone Geometry (Caves & Heightmap-Optional Landscapes — ADR-016)
`WorldTerrainConfig` is strictly a PoC map generator—**production zones are not tied to 2.5D heightfields**:
- Because `step_character` queries `GameLayer::WorldStatic` via `avian3d::SpatialQuery` without assuming a heightmap, any static `avian3d` collider works identically—including `Collider::trimesh`, compound colliders, and `Collider::heightfield`.
- Production zones will support **caves, overhangs, bridges, multi-story buildings, and dungeons**, allowing each zone/landscape to use **either**:
  - Chunked heightfields combined with static `Collider::trimesh` props/structures/caves, **or**
  - **Entire landscapes modeled purely as static triangle meshes (`Collider::trimesh`) with no heightmap at all**.

### Client Visuals, Camera & Action Combat (`mmo-client` & `mmo-sim` — ADR-018)
- **Characters & NPCs:** Colored capsules matching the `0.4m` radius / `1.0m` cylinder collider with distinct silhouettes (player backpack, Training Dummy crossbeam, hostile NPC pauldrons) and collapsed death pose, driven by visual rigs with 30 Hz frame interpolation (`overstep_fraction`) and exponential rollback error decay.
- **High-Angled Free-Cursor Camera:** High downward angle (`~49°` default pitch, scroll zoom, terrain clearance) with a free visible cursor; holding RMB temporarily locks & hides the cursor (`CursorGrabMode::Locked`) to orbit the camera smoothly.
- **Movement & Facing:** Omni-directional `WASD` runs at `100%` `RUN_SPEED` (`0.65x` uniformly in `mmo-sim` while `CastState` is active; movement does not interrupt casts). In combat or while casting, the character faces the cursor (or camera direction while holding RMB); out of combat, the character faces the movement direction when running and stays still when idle.
- **Aimed Skillshots & Telegraphs:** `mmo-sim::combat` provides pure frontal cleave cones, ground-clamped AoE circles, analytical swept-capsule + `avian3d` static world projectile collision (`step_projectile_segment`), and dodgeable enemy attack telegraph hit checks (`resolve_telegraph_hits`).

---

## 4. Prediction, Rollback Reconciliation & Remote Interpolation (`lightyear 0.31`)

`lightyear 0.31` drives client-side prediction, rollback reconciliation, and remote interpolation directly over `mmo-sim`'s `CharacterState` component (requiring `PredictionManager` initialized on the client per ADR-014):

```mermaid
flowchart LR
    IN["Client Input Sampling\n(lightyear_inputs_native)"] --> PRED["Local FixedUpdate\n(SimSet::Input -> Step on Predicted)"]
    SNAP["Server Confirmed Snapshot\n(lightyear Replication)"] --> CHK{"should_rollback_character_state\n(0.02m pos / 0.1 vel / grounded)"}
    CHK -- "Within tolerance" --> OK["Continue Smoothly"]
    CHK -- "Diverged" --> RB["lightyear Rollback:\nRewind & Re-Run FixedUpdate"]
    RB --> CORR["Visual Error Smoothing\n(Exponential Decay on Visual Rig)"]
```

- **Local Player (`Predicted`):** Runs `step_character` immediately in `FixedUpdate` for zero-latency feel, with frame interpolation between 30 Hz ticks and smooth exponential decay of any rollback position offset.
- **Remote Players (`Interpolated`):** `lightyear` buffers confirmed snapshots and interpolates `CharacterState` smoothly via `lerp_character_state` (shortest-arc yaw) without running local physics on remote entities.

---

## 5. Verification Strategy
- **Headless Physics Suite (`mmo-sim`):** Automated tests verify heightfield landing, blocking wall stopping, low ledge step-up, jumping arc & landing, walkable slope traversal, 12-slot spawn ring clearance, `SimSet` ordering, and zero `Changed<CharacterState>` when idle.
- **Simulated Network Tests (`mmo-server/tests/networking.rs`):** Automated localhost 2-client replication and `LinkConditioner` (100 ms RTT ± 20 ms jitter + 5% loss) prediction convergence + forced server override reconciliation tests.
- **Client Debug HUD (`F3` / `F4`):** Displays connection status, RTT, zone/session/entity IDs, position/speed/grounded state, remote players, and optional logical-position ghost capsule.
