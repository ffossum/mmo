# Option 2: Per-Continent Servers + Dedicated Instance Servers (~1k–3k CCU per Realm)

## Overview

A classic, battle-tested MMO realm architecture closely matching **Classic WoW's actual server model**. Clients connect to a lightweight **Gateway**, which routes traffic to either a **Continent Server** (one Bevy process per major continent, e.g., Kalimdor / Eastern Kingdoms) or an on-demand **Instance Server** (one isolated Bevy process per dungeon, raid, or battleground).

```mermaid
flowchart LR
    Clients["Bevy Clients"] -- "QUIC (quinn)" --> GW["Gateway / Edge Proxy"]
    GW --> Auth["Auth & Character Service"]
    GW --> Social["Social / Chat / Party / Auction Service"]
    GW --> ContA["Continent A Server\n(Bevy + avian3d)"]
    GW --> ContB["Continent B Server\n(Bevy + avian3d)"]
    GW --> Inst1["Dungeon Instance 1\n(Bevy + avian3d)"]
    GW --> InstN["Dungeon Instance N\n(Bevy + avian3d)"]
    Auth --> DB[("PostgreSQL")]
    Social --> DB
    ContA --> DB
    ContB --> DB
    Inst1 --> DB
```

## How It Works

- **Gateway / Edge Proxy:** Terminates client QUIC connections, authenticates sessions, enforces rate limits/anti-DDoS, and forwards packets to whichever simulation server currently owns the player's entity. The client maintains **one** persistent connection even when switching servers.
- **Continent Servers:** Each large open-world continent runs as its own headless Bevy + `avian3d` process with its own physics world and fixed-timestep simulation loop.
- **Instance Servers:** Whenever a party steps into a dungeon portal, a coordinator spins up (or assigns from a warm pool) a lightweight Bevy + `avian3d` instance process. When everyone leaves, it shuts down cleanly.
- **Server Transitions (Portal-Only):** Server handoffs **only** happen at explicit loading boundaries (entering/leaving a dungeon, taking a boat/zeppelin between continents, or teleporting via hearthstone/portal):
  1. Source server freezes/saves character state and hands off ownership token.
  2. Target server loads character entity at the destination spawn point.
  3. Gateway flips the client's active route and sends a zone-load message.
  - **No cross-border ghost entities** and **no live physics handoffs** are needed!
- **Realm Services (Out-of-Band):** Auth, Character Select, Global/Whisper/Guild Chat, Party/Raid rosters, Mail, and Auction House live outside the simulation processes so they remain seamless across continents and dungeons.

## Pros

- **Authentic Classic WoW scale & feel:** ~1,000–3,000 players per realm (split across 2+ continents and dozens of dungeon instances) hits the exact social sweet spot of Classic WoW.
- **Clean `avian3d` isolation:** Every dungeon, raid, and continent gets its own dedicated `avian3d` physics solver. A 40-player raid boss fight cannot lag the open world.
- **No distributed physics headaches:** Because transitions only occur at portals/loading screens, you never have to synchronize colliders, projectiles, or combat across live server borders.
- **Strong fault isolation:** A crash in an instance only affects that 5-player dungeon group; a crash on Continent A doesn't drop players on Continent B or in dungeons.
- **Clean operational story:** Much simpler to reason about, test locally, and deploy than live spatial sharding.

## Cons

- **Per-continent vertical ceiling:** A single very crowded continent (e.g., 1,500+ players simultaneously in one open-world continent) still shares one Bevy/`avian3d` tick loop.
- **Requires Gateway + Realm Services:** More moving parts than a monolith (internal RPC/messaging between Gateway, Simulation, and Social services).
- **World-boss / city-raid hotspots:** If 500 players gather in one capital city on a continent, that continent's tick rate will feel the load (though spatial interest management limits network bandwidth).

## Scaling Profile

- **Ceiling:** ~1,000–3,000 concurrent players per realm (e.g., ~500–800 per continent + 1,000+ spread across concurrent dungeon/raid/BG instances).
- **Bottleneck:** Single continent's `avian3d` physics + AI tick rate during peak open-world population.

## Evolution from PoC

1. **PoC:** Single `server` binary running Bevy + `avian3d` (with internal modular boundaries for `gateway`, `simulation`, `persistence`) + `client` binary.
2. **Phase N:** Extract `gateway` and `world-sim` as separate processes talking over an internal message bus; support portal handoff between 2 maps/instances.
3. **Production:** Add `auth`, `social`, instance manager, and PostgreSQL persistence.
4. **Optional Future Escape Hatch:** Because the Gateway + Simulation boundary already exists, you can still upgrade a hot continent to **Option 3 (Distributed Zones)** later if you ever exceed single-continent capacity.

## Best For

- Teams who want **authentic Classic WoW realm architecture** and solid `avian3d` scalability **without** taking on the complexity of live cross-border entity replication and ghost physics.
