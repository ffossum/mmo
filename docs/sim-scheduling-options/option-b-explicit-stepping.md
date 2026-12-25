# Option B: Explicit Stepping in Server and Client

## Overview

`MmoSimPlugin` acts purely as an **environment & physics foundation plugin**—registering the minimal `avian3d` spatial-query plugins, `Time<Fixed>` (30 Hz), and `WorldTerrainConfig` static colliders—while leaving `step_character(...)` invocation explicitly up to `mmo-server` and `mmo-client`.

```mermaid
flowchart LR
    SIM["MmoSimPlugin\n(Terrain + Minimal avian3d SpatialQuery + 30 Hz Time)"]
    SRV["mmo-server FixedUpdate\n(Receive inputs -> call mmo_sim::step_character -> update AOI)"]
    CLI["mmo-client FixedUpdate\n(Filter With<Predicted> -> call mmo_sim::step_character -> sync visuals)"]

    SIM --> SRV
    SIM --> CLI
```

## How It Works

- `MmoSimPlugin` does **not** register `step_characters_system` in `FixedUpdate`.
- **`mmo-server`** registers its own explicit chain in `FixedUpdate`:
  1. Read incoming `lightyear` client inputs for each active player entity.
  2. Call `mmo_sim::step_character(state, input, SIM_DT, &spatial_query, &filter)`.
  3. Update `CharacterState` and `Transform`, then run server-only systems (AOI updates, dirty-persistence flags, zone boundary checks).
- **`mmo-client`** registers its own explicit chain in `FixedUpdate`:
  1. Query **only** `With<Predicted>` local player entity (making it impossible to step remote `Interpolated` entities by mistake).
  2. Call `mmo_sim::step_character(state, input, SIM_DT, &spatial_query, &filter)`.
  3. Update `CharacterState` and `Transform`.

## Pros

- **Zero hidden scheduling:** Opening `mmo-server` or `mmo-client` shows the entire `FixedUpdate` execution chain in one explicit `.chain()` call—no cross-crate `SystemSet` hunting.
- **Explicit entity scoping:** Client query directly includes `With<Predicted>`; server query can include `With<ServerSimulated>` or zone-authority markers without coupling `mmo-sim` to `lightyear` marker types.
- **Total flexibility:** Easy to insert custom pre/post logic (e.g., server stun/root overrides, speed buffs, or custom replay loops) directly around the `step_character` call.

## Cons

- **Small boilerplate duplication:** Both `mmo-server` and `mmo-client` repeat the `Query` loop and `Transform` assignment (`translation = next.position; rotation = Quat::from_rotation_y(next.yaw)`).
- **Slight drift risk:** If future movement logic adds a new component update alongside `CharacterState` (e.g., animation/stance state), both server and client wrapper systems must be updated in lockstep.

## Best For

- Teams that strongly prefer explicit local control flow over shared Bevy `SystemSet`s, or expect server and client `FixedUpdate` wrappers to diverge significantly (e.g., server-only buff/crowd-control modifiers and anti-cheat checks interleaved around movement).
