# Option 1: Single Monolithic World Server (~100–500 CCU)

## Overview

A single Rust/Bevy server process simulates the entire game world—all continents, dungeons, NPCs, combat, physics (`avian3d`), chat, and persistence coordination—inside one Bevy `App` / `World`.

```mermaid
flowchart LR
    C1["Bevy Client 1"] -- "QUIC (quinn)" --> S["Monolithic Bevy Server\n(Auth + World + Physics + Chat)"]
    C2["Bevy Client 2"] -- "QUIC (quinn)" --> S
    CN["Bevy Client N"] -- "QUIC (quinn)" --> S
    S --> DB[("Storage\n(SQLite -> PostgreSQL)")]
```

## How It Works

- **Networking:** Clients connect directly to the world server over QUIC (`quinn`).
- **Simulation & Physics (`avian3d`):** Every zone, player, NPC, and dungeon exists in a single Bevy `World` (or multiple `World` instances inside one process, though typically a single shared physics space unless manually separated).
- **Transitions:** Walking anywhere in the world or entering a dungeon is just a coordinate teleport (plus visibility/layer filtering for instances). No network handoffs or entity serialization across processes.
- **Global Systems:** Chat, guilds, parties, trading, and auction house all operate directly in-memory with zero distributed coordination.
- **Persistence:** Async worker pool writes dirty character/world state to storage (SQLite in PoC, PostgreSQL later).

## Pros

- **Simplest architecture:** Zero distributed-systems complexity, no gateway routing, no cross-process entity migration, no ghost entities.
- **Easiest debugging & testing:** You can inspect the entire game state in one process and write deterministic end-to-end integration tests trivially.
- **Strong consistency:** Trades, loot rolls, and guild banks are simple in-memory mutations backed by database transactions.
- **Fastest time to playable game:** All engineering effort goes directly into gameplay systems rather than infrastructure.

## Cons

- **Hard CPU & `avian3d` bottleneck:** Running server-authoritative `avian3d` physics, collision detection, AI, and combat for everyone in one tick loop hits a vertical ceiling quickly—typically a few hundred concurrent active players before tick latency degrades.
- **Zero fault isolation:** A panic, memory leak, or heavy AoE raid fight in one dungeon lags or crashes every player on the server.
- **No zero-downtime rolling updates:** Any server restart disconnects the entire player base.
- **No horizontal scaling:** Adding more machines does not increase single-realm capacity.

## Scaling Profile

- **Ceiling:** ~100–500 concurrent players with full `avian3d` character physics and NPC AI.
- **Bottleneck:** Single-world `avian3d` broadphase/narrowphase + fixed-timestep tick budget (e.g., 20–30 Hz).

## Evolution from PoC

- The PoC *is* essentially the final topology; future work just adds gameplay systems, spatial interest management, and PostgreSQL persistence.
- Moving out of Option 1 later into Option 2 or 3 requires introducing a Gateway, separating Auth/Social state, and making entity IDs / session ownership process-agnostic—which is much cheaper if planned from day 1.

## Best For

- Small private-server, indie co-op RPG, or learning project where ~100–500 concurrent players per server is sufficient and operational simplicity is the #1 priority.
