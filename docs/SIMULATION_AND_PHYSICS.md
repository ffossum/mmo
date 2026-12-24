# Simulation, Physics & Prediction Specification

## 1. Shared Headless Simulation (`mmo-sim`)

To make **server-authoritative movement** feel instantaneous on the client, both the server (`mmo-server`) and client (`mmo-client`) execute the **exact same physics and movement systems** from `mmo-sim`.

- **Engine:** Bevy `0.20` (headless subset in `mmo-sim`: `bevy_ecs`, `bevy_app`, `bevy_time`, `bevy_transform`, `bevy_math`) + `avian3d` `0.8`.
- **Fixed Timestep:** `Time<Fixed>` locked to **`30 Hz`** (`33.333 ms` per step). `avian3d` runs inside `FixedPostUpdate` (its default Bevy fixed-timestep schedule), right after our movement intent systems in `FixedUpdate`.
- **No Rendering Coupling:** `mmo-sim` never spawns meshes, materials, cameras, or lights. The client observes `mmo-sim` entity components (`Character`, `Transform`, `WorldTerrain`) and attaches visual meshes separately.

---

## 2. Character Controller Design on `avian3d`

Classic WoW movement feels snappy, responsive, and grounded—not floaty like unconstrained rigid-body spheres. We build a **kinematic/hybrid character controller** directly on `avian3d`:

### Entity Physics Setup
- **Collider:** `Collider::capsule(radius = 0.4, length = 1.0)` (total height `1.8m`, matching a human-scale character).
- **Body Type:** `RigidBody::Kinematic` (driven by explicit `avian3d` shape-casts / move-and-slide queries in `FixedUpdate`), OR `RigidBody::Dynamic` with locked rotation (`LockedAxes::ROTATION_LOCKED`) and direct velocity control.
  - **Recommended default for `mmo-sim`:** `RigidBody::Kinematic` with `avian3d::spatial_query::SpatialQuery` **collide-and-slide** + ground shape-cast.
  - *Why Kinematic + `avian3d` `SpatialQuery`?* It gives 100% deterministic, crisp Classic WoW feel (instant horizontal acceleration/deceleration, exact max slope angle, clean step-up over stairs/lips, no unintentional player-vs-player rigid-body pushing exploits, and **predictable rollback/replay** during client reconciliation without destabilizing `avian3d`'s full dynamic constraint solver!).
  - Full `avian3d` static colliders (`Collider::heightfield`, `Collider::trimesh`, `Collider::cuboid`) represent the terrain and world obstacles, and `avian3d`'s spatial acceleration structure (`SpatialQuery` / BVH) powers all character collision sweeps, ground checks, and future line-of-sight/spell raycasts.

### Movement Constants (Shared in `mmo-sim::movement`)
| Parameter | Default Value | Notes |
| :--- | :--- | :--- |
| `RUN_SPEED` | `7.0 m/s` | Classic WoW baseline run speed (~7 yd/s) |
| `BACKPEDAL_MULTIPLIER` | `0.65` | Slower backward movement (classic MMO feel) |
| `JUMP_VELOCITY` | `8.0 m/s` | Crisp jump arc |
| `GRAVITY` | `-24.0 m/s²` | Snappier than real-world `-9.81` to avoid floatiness |
| `MAX_SLOPE_ANGLE` | `45°` | Steeper surfaces slide downward instead of climbing |
| `STEP_HEIGHT` | `0.45 m` | Smooth step-up over small terrain lips / stairs |

### Per-Tick Deterministic Step Function
Given `(CharacterState, InputCommand, dt)` and read-only access to `SpatialQuery`:
1. Validate & clamp `InputCommand` (`move_forward`, `move_right` normalized to unit length; `yaw` finite).
2. Convert local `(move_forward, move_right)` into world-space XZ wish direction using `yaw` (applying `BACKPEDAL_MULTIPLIER` when `move_forward < 0`).
3. Ground check via downward capsule cast (`SpatialQuery::cast_shape`).
4. If grounded: set horizontal velocity directly to `wish_dir * speed`; if `input.jump`, set `velocity.y = JUMP_VELOCITY` and `grounded = false`.
5. If airborne: apply `GRAVITY * dt` to `velocity.y` (limited air steering to preserve classic jump commitment).
6. Run bounded **collide-and-slide** (up to 4 iterations per tick) using `SpatialQuery::cast_shape` against static world geometry (`LayerMask::WORLD_STATIC`), respecting `MAX_SLOPE_ANGLE` and `STEP_HEIGHT`.
7. Output updated `CharacterState { position, velocity, yaw, grounded }`.

Because this step function is pure with respect to `(CharacterState, InputCommand, static_world_colliders)`, **rolling back and replaying 10 ticks on the client is fast, exact, and completely side-effect-free**.

---

## 3. Shared Landscape & PoC Geometry

### Deterministic World Terrain (`mmo-sim::terrain`)
In the PoC, both server and client construct the exact same 3D landscape from a shared `WorldSeed` and deterministic height function (e.g., gentle rolling hills + central flat plaza + sloped ramps + a few geometric obstacle blocks/pillars):
- **Physics Representation (`mmo-sim`):** `avian3d` `Collider::heightfield` built from the deterministic height grid + `Collider::cuboid` static obstacles on `CollisionLayer::WorldStatic`.
- **Visual Representation (`mmo-client`):** Procedural `Mesh` generated from the exact same height grid (vertex colors/checker shading by slope & elevation so movement and hills are visually obvious), plus simple geometric primitives for obstacles.

### PoC Character Visuals (`mmo-client`)
- **Body:** Colored capsule mesh matching the `avian3d` capsule collider (`radius = 0.4`, `length = 1.0`).
- **Facing Indicator:** Small visor/nose box or cone attached to the front of the capsule so yaw rotation is immediately legible.
- **Nameplate / Visual Distinction:** Distinct color per player entity; optional simple debug overlay showing ping, tick, prediction error, and server vs predicted ghost toggle (`F3`).

### Classic WoW–Style Camera (`mmo-client`)
- Third-person orbit camera behind the character with scroll-wheel zoom.
- **Right-click drag:** Rotates both camera and character `yaw` (strafing with `A`/`D` or `Q`/`E`).
- **Left-click drag:** Orbits camera independently around the character without turning the character.
- **WASD + Space:** Standard movement and jumping.

---

## 4. Client-Side Prediction (CSP) & Reconciliation

```mermaid
flowchart LR
    IN["Sample Input\n(seq = N)"] --> BUF["Push to Input Ring Buffer\n(cap = 128)"]
    IN --> SEND["Send InputBundle\n(QUIC Datagram)"]
    BUF --> PRED["Run mmo-sim step()\nLocally (Immediate Feel)"]
    SNAP["Receive WorldSnapshot\n(last_processed_seq = K)"] --> DIFF{"Compare Authoritative State(K)\nvs Predicted History(K)"}
    DIFF -- "Error <= epsilon (0.02m)" --> PRUNE["Drop inputs <= K\n(In Sync)"]
    DIFF -- "Error > epsilon" --> REWIND["Reset Local State to Server(K)\nReplay Buffered Inputs (K+1..N)"]
    REWIND --> SMOOTH["Blend Visual Mesh Offset\nExponentially to Zero"]
```

### Reconciliation Rules
1. Every fixed tick `N`, the client stores `(seq = N, InputCommand, PredictedCharacterState)` in a bounded ring buffer.
2. When a `WorldSnapshot` arrives with `last_processed_input_seq = K`:
   - Ignore if `K` is older than a previously processed snapshot.
   - Discard all buffered entries `< K`.
   - Compare the server's authoritative `(position, velocity, grounded)` at `K` against the client's recorded `PredictedCharacterState` at `K`.
   - If `distance(server_pos, predicted_pos) <= 0.02m` and velocity error is negligible: **no correction needed**.
   - Otherwise (**misprediction**, e.g., packet loss, bump, or server teleport):
     1. Snap the logical simulation state to the server's state at `K`.
     2. Replay every remaining buffered input `K+1 ..= N` through the exact same `mmo-sim` step function in a single frame.
     3. Compute `visual_error_offset = old_visual_pos - new_logical_pos`.
     4. If `visual_error_offset.length() > 3.0m` (e.g., teleport): snap visuals immediately. Otherwise, decay `visual_error_offset` smoothly toward `Vec3::ZERO` over ~100ms in `Update` so corrections feel buttery rather than jarring.

---

## 5. Remote Entity Interpolation

Other players cannot be predicted accurately from unknown inputs, so remote entities are rendered slightly in the past using an **Interpolation Buffer**:

- **Snapshot Buffer:** Each remote entity maintains a time-ordered ring buffer of received `(server_tick, position, velocity, yaw)` samples.
- **Render Delay:** Render time trails the estimated server clock by **`interpolation_delay = 100 ms`** (3 ticks at 30 Hz), absorbing normal network jitter and occasional dropped datagrams without stalling.
- **Interpolation:** Find surrounding snapshots `(S0, S1)` bracketing `render_time` and compute `alpha = (render_time - t0) / (t1 - t0)`:
  - Position: Linear interpolation (`lerp`) or cubic Hermite spline using velocities.
  - Yaw: Shortest-angle slerp (`Quat::slerp`).
- **Bounded Extrapolation:** If packet loss starves the buffer past the latest snapshot, extrapolate gently using last known velocity for up to `150 ms` max, then hold position until fresh snapshots arrive (preventing remote players from flying through walls during a lag spike).

---

## 6. Verification Strategy

- **Determinism Unit Tests (`mmo-sim`):** Running the same sequence of `InputCommand`s on two independent headless Bevy worlds produces bitwise-identical (or `< 1e-5m`) transforms.
- **Simulated Network Harness (`mmo-net` / integration tests):** Artificial latency (50ms, 150ms), jitter (±20ms), and packet loss (5%, 10%) injected in automated tests verify that client reconciliation converges within tolerance and never diverges unboundedly.
- **Client Debug HUD (`F3`):** Optional toggle displaying server authoritative ghost wireframe next to predicted capsule, RTT, tick offset, and reconciliation count.
