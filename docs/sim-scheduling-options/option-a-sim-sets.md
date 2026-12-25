# Option A: Shared `SimSet` Stages inside `MmoSimPlugin`

## Overview

`MmoSimPlugin` owns both the shared physics/terrain environment **and** the shared character stepping system, exposing explicit ordered `SystemSet` stages in `FixedUpdate` so `mmo-server`, `mmo-client`, and `lightyear 0.31` plug in cleanly without ordering races.

```mermaid
flowchart LR
    subgraph FixedUpdate["Bevy FixedUpdate (30 Hz) — Also Re-Run by lightyear on Rollback"]
        IN["SimSet::Input\n(lightyear input apply /\nserver input intake)"]
        STEP["SimSet::Step\n(mmo-sim: step_characters_system)"]
        POST["SimSet::PostStep\n(server telemetry /\nclient visual sync)"]
        IN --> STEP --> POST
    end
```

## How It Works

- `mmo-sim` defines:
  ```rust
  #[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
  pub enum SimSet {
      /// Populate `PendingInput` (or `lightyear` `ActionState`) before movement.
      Input,
      /// Execute `step_character` and update `CharacterState` + `Transform`.
      Step,
      /// Post-movement hooks (AOI grid updates, animation flags, metrics).
      PostStep,
  }
  ```
- `MmoSimPlugin` configures `(SimSet::Input, SimSet::Step, SimSet::PostStep).chain()` in `FixedUpdate` and registers `step_characters_system.in_set(SimSet::Step)`.
- **On `mmo-server`:** All simulated players carry `PendingInput` (populated by `lightyear`'s server input buffer in `SimSet::Input`). `SimSet::Step` advances every player authoritatively.
- **On `mmo-client`:**
  - Only the **local `Predicted` player** carries `PendingInput` (populated by `lightyear`'s client input system in `SimSet::Input`).
  - **Remote `Interpolated` players** do *not* carry `PendingInput`, so `step_characters_system` skips them automatically and `lightyear`'s interpolation plugin drives their `Transform`.
  - When `lightyear` detects a server misprediction, it rewinds `CharacterState` to the confirmed tick and re-runs `FixedUpdate`—executing the exact same `SimSet::Input` → `SimSet::Step` pipeline automatically.

## Pros

- **Idiomatic `lightyear` integration:** Matches `lightyear`'s exact rollback model (shared `FixedUpdate` simulation systems running identically on server and predicted client entities).
- **Single source of truth:** Character stepping, `Transform` updates, and tick advancement live in one place (`mmo-sim`), preventing accidental server/client drift.
- **Minimal boilerplate** in `mmo-server` and `mmo-client`.

## Cons

- **Cross-crate ordering indirection:** You must remember to attach server/client `FixedUpdate` systems to the right `SimSet` (`.in_set(SimSet::Input)` or `.in_set(SimSet::PostStep)`) rather than seeing all systems in one chain in `main.rs`.
- **Component-driven scoping:** Relies on ensuring remote interpolated entities never accidentally receive `PendingInput`.

## Best For

- Projects using **`lightyear`** (or any rollback-via-`FixedUpdate` networking framework) where sharing the `FixedUpdate` simulation system directly is the cleanest way to keep prediction and server authority aligned.
