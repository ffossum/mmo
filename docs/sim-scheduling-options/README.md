# `MmoSimPlugin` Scheduling Options Comparison

This directory documents the two candidate scheduling architectures for `mmo-sim`'s character movement system (`step_character`) as we integrate **`lightyear 0.31`** (client-side prediction, rollback/reconciliation, and remote entity interpolation) in Phases 2–3.

> **Status:** **Accepted — Option A (`SimSet` Stages)** (recorded in `DECISION_LOG.md` as ADR-013). Both options are retained here as architectural context.

## Option Documents

1. [option-a-sim-sets.md](./option-a-sim-sets.md) — **Shared `SimSet` Stages inside `MmoSimPlugin`** (`SimSet::Input` → `SimSet::Step` → `SimSet::PostStep`)
2. [option-b-explicit-stepping.md](./option-b-explicit-stepping.md) — **Explicit Stepping in Server & Client** (`MmoSimPlugin` owns only terrain, `avian3d` spatial queries, and 30 Hz `Fixed` time)

## Side-by-Side Comparison

| Dimension | Option A: `SimSet` Stages | Option B: Explicit Stepping |
| :--- | :--- | :--- |
| **Where `step_characters_system` lives** | Once in `mmo-sim` (`SimSet::Step` in `FixedUpdate`) | Separate systems in `mmo-server` and `mmo-client` calling `mmo_sim::step_character` |
| **Fit with `lightyear 0.31` Rollback** | **Idiomatic.** `lightyear` re-runs `FixedUpdate` automatically during rollback; shared `SimSet::Step` runs identically on server and client predicted entities (`With<Predicted>`) with zero duplicated stepping code. | Works, but server and client must independently keep their query filters, transform sync, and rollback ordering identical. |
| **Remote Entity Filtering** | Clean via component filter (only entities carrying `PendingInput` / `ActionState` are stepped; remote `Interpolated` entities are untouched). | Explicit query in `mmo-client` (`With<Predicted>` only). |
| **Control Flow Visibility** | Slightly indirect (ordered via Bevy `SystemSet`s across crates). | Fully explicit in each binary's `FixedUpdate` schedule. |
| **Boilerplate / Drift Risk** | Minimal; single place for transform/state synchronization. | Small duplication of query & `Transform` sync between server and client. |

## Preliminary Recommendation

With **`lightyear 0.31`** adopted for networking and rollback, **Option A (`SimSet` stages)** aligns directly with `lightyear`'s recommended shared-`FixedUpdate` pattern: both client (during live prediction and rollback) and server execute the exact same `mmo-sim` movement system in `FixedUpdate`, while entity-level marker components (`Predicted` vs `Interpolated`) naturally scope which entities are stepped.
