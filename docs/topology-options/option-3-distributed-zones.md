# Option 3: Realm-Based Distributed Zones + Instance Servers (~2k–5k+ CCU per Realm)

## Overview

A modern, production-grade MMO architecture that preserves the **Classic WoW realm community** while horizontally scaling open-world simulation. Each continent is partitioned into static **Zone Servers** (e.g., Elwynn Forest, Westfall, Duskwood, Stormwind), alongside on-demand **Instance Servers** for dungeons/raids and out-of-band **Gateway / Auth / Social** services.

```mermaid
flowchart LR
    Clients["Bevy Clients"] -- "QUIC (quinn)" --> GW["Gateway / Edge Proxy"]
    GW --> Auth["Auth & Character Service"]
    GW --> Social["Social / Chat / Guild / Auction Service"]

    subgraph Continent["Seamless Continent (Static Zones)"]
        Z1["Zone A Server\n(Bevy + avian3d)"]
        Z2["Zone B Server\n(Bevy + avian3d)"]
        Z1 <-- "Border Ghost Sync\n& Handoff" --> Z2
    end

    GW --> Z1
    GW --> Z2
    GW --> Inst["Instance Servers\n(Dungeons / Raids / BGs)"]

    Z1 --> DB[("PostgreSQL")]
    Z2 --> DB
    Inst --> DB
    Auth --> DB
    Social --> DB
```

## How It Works

- **Gateway / Edge Proxy:** Clients maintain a single QUIC connection to the Gateway. The Gateway hides backend topology completely—routing player inputs to whichever Zone or Instance Server currently has authority over the player, and merging replicated state snapshots for the client.
- **Static Zone Servers:** Large continents are divided along natural geographic boundaries (mountain passes, bridges, zone borders, city gates) into static zones. Each zone runs its own headless Bevy + `avian3d` simulation loop.
- **Seamless Border Handoff & Ghost Entities:**
  - Each zone has a thin **overlap/border band** (e.g., 50–100m near zone edges, typically placed in low-density chokepoints like roads/bridges/passes).
  - **Authority:** Every entity has exactly *one* authoritative Zone Server at any moment (preventing split-brain physics).
  - **Ghost Visibility:** Neighboring Zone Servers replicate read-only "ghost" state (transform, velocity, animation/appearance) for entities inside the border band so players approaching a zone line smoothly see players/NPCs on the other side.
  - **Handoff with Hysteresis:** When a player crosses the border + a small hysteresis buffer (e.g., 5–10m, preventing ping-ponging on the line), Zone A transfers authoritative ownership to Zone B, and the Gateway updates the player's authoritative route seamlessly—no loading screen.
- **Instance Servers:** Dungeons, raids, and battlegrounds spin up as isolated Bevy + `avian3d` worlds, entered via portal handoffs (same as Option 2).
- **Out-of-Band Services:** Auth, Character Select, Chat, Parties/Raids, Guilds, Mail, Auction House, and Persistence Coordinator run as dedicated services (with Redis/Valkey or an internal pub/sub bus for real-time cross-zone events).

## Pros

- **Best `avian3d` scaling for Classic WoW:** Full server-authoritative `avian3d` physics is CPU-intensive. Splitting continents by zone gives each zone its own physics solver, broadphase, and fixed-timestep tick budget—easily supporting 2,000–5,000+ concurrent players per realm.
- **Seamless continent exploration:** Walking from Elwynn Forest into Westfall or Stormwind feels completely seamless with zero loading screens.
- **Natural geographic boundaries:** Unlike dynamic meshing, zone borders are designer-placed at natural chokepoints (bridges, gates, passes), keeping cross-border traffic and combat interactions minimal.
- **Strong fault & load isolation:** A 300-player PvP battle in Stranglethorn Vale or a crowded capital city only stresses *that* zone server; neighboring zones stay at a rock-solid tick rate.
- **Incremental build path:** Starts simple as a single zone in the PoC and scales horizontally without changing the client architecture.

## Cons

- **Cross-border complexity:** Requires designing entity ownership transfer (handoff protocol), hysteresis, read-only ghost replication near zone borders, and clear rules for edge-case cross-border actions (e.g., casting a spell or pulling an NPC across a zone line).
- **Distributed state coordination:** Cross-zone systems (party frames, whispers, zone-wide chat, trading/auction, anti-duplication on handoff) require careful idempotency and messaging guarantees.
- **More operational overhead:** Zone registry/orchestration, health checks, and internal service communication (e.g., gRPC/NATS/internal QUIC).

## Scaling Profile

- **Ceiling:** ~2,000–5,000+ concurrent players per realm (scalable by splitting dense zones or adding capital-city zones + unlimited dungeon instances).
- **Bottleneck:** Single *zone* hotspot (e.g., 500+ players packed into one city square). Mitigation: optional layering/phasing of overpopulated zones if ever needed.

## Evolution from PoC

1. **PoC:** Client + Single Server (structured cleanly into `protocol`, `sim`, `server`, `client` crates with explicit `ZoneId` and `Session` abstractions).
2. **Phase N (Gateway + Multi-Zone):** Split out the `gateway` binary and run 2 static `zone-server` processes side-by-side with border handoff and ghost sync.
3. **Production:** Add `instance-manager`, `auth`, `social`, PostgreSQL persistence, and internal pub/sub.

## Best For

- A **modern production-grade Classic WoW architecture** that keeps full server-authoritative `avian3d` physics viable at real MMO realm populations without over-engineering into dynamic spatial meshing.
