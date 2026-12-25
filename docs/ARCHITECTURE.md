# Goal Technical Architecture

## 1. Vision & Design Principles

This project is a **Classic WoW–inspired MMORPG** with both server and client written in **Rust** using **Bevy (`0.20`)**, **`avian3d` (`0.8`)**, and **`lightyear` (`0.31`)**, targeting native desktop clients (macOS, Windows, Linux).

Our architecture follows six core principles:

1. **Classic Single-World Feel, Modern Internals:** Deliver tight-knit ~2,000–5,000 CCU realm communities where **everyone on a realm shares one world (no zone layering)**, with seamless continent exploration and instanced dungeons/raids—built with Rust safety, Bevy ECS parallelism, and battle-tested networking (`lightyear`).
2. **Server Authority First:** The server is the sole authority for movement, collision, combat, economy, and progression. Clients predict locally and reconcile smoothly against authoritative snapshots via `lightyear`.
3. **Shared Simulation (`mmo-sim`):** Movement, character physics, and world collision live in a shared headless crate (`mmo-sim`) compiled identically into both the server and client so prediction and authority stay tightly aligned.
4. **Horizontal Physics Scalability:** Server-authoritative `avian3d` spatial queries are partitioned across **Static Zone Servers** and **Dedicated Instance Servers**, with unused dynamic solver plugins disabled until needed and idle grounded characters sleeping cleanly.
5. **Use Proven Libraries, Own the MMO Architecture:** Leverage `lightyear 0.31` for Client ↔ Zone transport, binary delta replication, CSP/rollback, interpolation, and AOI priority budgeting—while keeping Zone-to-Zone handoff, Auth, Social, and `mmo-storage` persistence cleanly decoupled.
6. **Headless-First Testability & Portability:** All server and simulation code compiles without GPU/windowing dependencies (`bevy_render` / `bevy_winit`) and avoids platform-specific APIs so future Linux/Windows builds work cleanly.

---

## 2. Target System Topology (Realm-Based Distributed Zones)

Each **Realm** supports **~2,000–5,000+ concurrent players** via an Auth/Edge Coordinator, static Zone Servers for seamless continents, ephemeral Instance Servers for dungeons/raids/battlegrounds, and out-of-band Realm Services.

```mermaid
flowchart TB
    subgraph Clients["Native Desktop Clients (macOS / Windows / Linux)"]
        C1["Bevy Client\n(Render + lightyear CSP/Interp + avian3d)"]
        C2["Bevy Client\n(Render + lightyear CSP/Interp + avian3d)"]
    end

    subgraph Edge["Auth & Routing Tier"]
        AUTH["Auth & Character Service\n(Login, Char Select, Signed Handoff Tokens)"]
        COORD["Zone & Instance Coordinator\n(Registry, Routing, Ownership Fencing)"]
    end

    subgraph RealmServices["Realm Services (Out-of-Band)"]
        SOCIAL["Social & Economy Service\n(Chat, Party, Guild, Mail, AH)"]
    end

    subgraph Simulation["Simulation Tier (Headless Bevy + lightyear + avian3d)"]
        subgraph Continent["Seamless Continent (Static Zones)"]
            ZA["Zone A Server\n(e.g. Capital City)"]
            ZB["Zone B Server\n(e.g. Surrounding Forest)"]
            ZA <-- "Border Ghost Sync &\nNon-Combat Corridor Handoff" --> ZB
        end
        INST1["Instance Server 1\n(Dungeon / Raid)"]
        INSTN["Instance Server N\n(Battleground)"]
    end

    subgraph Data["Data & Messaging Tier"]
        BUS["Internal Message Bus\n(NATS or Redis/Valkey Streams)"]
        REDIS[("Redis / Valkey\n(Sessions, Presence, Leases)")]
        PG[("PostgreSQL\n(ACID Source of Truth)")]
    end

    C1 -- "Auth / Handoff Token" --> AUTH
    C1 -- "lightyear (UDP/QUIC)" --> ZA
    C2 -- "lightyear (UDP/QUIC)" --> ZB
    C1 -. "Out-of-Band Social" .-> SOCIAL

    ZA <--> BUS
    ZB <--> BUS
    INST1 <--> BUS
    SOCIAL <--> BUS
    COORD <--> BUS

    AUTH --> PG
    SOCIAL --> PG
    ZA --> PG
    ZB --> PG
    INST1 --> PG
    COORD --> REDIS
    AUTH --> REDIS
```

### Component Responsibilities

| Component | Runtime | Responsibilities |
| :--- | :--- | :--- |
| **Desktop Client (`mmo-client`)** | Bevy 3D + `lightyear 0.31` + `avian3d` | Rendering, audio, input capture, local movement prediction & rollback reconciliation, remote entity interpolation, UI, and seamless Zone Server handoff via signed tokens. |
| **Zone Server (`mmo-server`)** | Headless Bevy + `lightyear 0.31` + `avian3d` | Authoritative 30 Hz simulation of one static open-world zone: movement, spatial queries, dynamic priority AOI, NPCs, combat, border ghost sync, and entity handoff. |
| **Instance Server (`mmo-server --mode=instance`)** | Headless Bevy + `lightyear 0.31` + `avian3d` | Same engine as Zone Server, spawned dynamically per dungeon/raid/battleground lifecycle; shut down when empty. |
| **Auth & Character Service** | Async Rust + `mmo-storage` | Login, character creation/selection, and issuance of signed short-lived `lightyear` connection/handoff tokens pointing clients at the right Zone or Instance Server. |
| **Social & Economy Services** | Async Rust + `mmo-storage` | Cross-zone systems kept completely off the 30 Hz zone tick: whispers, global/guild/party chat, party/raid rosters, guilds, mail, and Auction House. |
| **Zone & Instance Coordinator** | Async Rust + Redis/Valkey | Zone/instance registry, health checks, monotonic `OwnershipEpoch` fencing leases, and handoff token brokering. |

---

## 3. Distributed Zone Mechanics & Crowded Capital Cities

### Static Zone Borders (No Cross-Border Combat)
Static zones are partitioned along **narrow non-combat geographic chokepoints** (mountain passes, city gates, bridges, transition corridors).

- **Single Authority:** Every entity has **exactly one** authoritative Zone Server holding a monotonically increasing `OwnershipEpoch` (fencing token).
- **No Cross-Border Combat:** Combat, spell casting, and NPC aggro never cross a zone boundary. Open-world NPCs leash before leaving their home zone. This eliminates distributed combat locking while keeping exploration seamless.
- **Border Ghost Entities & Hysteresis Handoff:**
  - Entities inside the border overlap band (e.g., 50m) are published as read-only ghost transforms over the internal bus (NATS/Redis) so the neighboring Zone Server spawns lightweight proxy entities into its `lightyear` visibility stream.
  - Crossing the border + hysteresis buffer (+8m) triggers an atomic handoff: Zone A persists/hands off entity state with `epoch + 1` to Zone B, Zone B spawns the authoritative entity, and the client receives a signed `ZoneHandoff` message to switch its `lightyear` connection cleanly to Zone B.
- **Dungeons & Continents (Portal Handoff):** Entering an instance or crossing continents uses an explicit atomic portal transfer with a loading screen.

### Scaling Crowded Capital Cities Without Layering
To keep all realm players in **one unified world** (zero layering) while supporting 300–600+ concurrent players in a major capital city:
1. **Dynamic Priority & Rate-Decaying AOI:** Tier `lightyear` replication frequency by distance, movement, and social priority (party/target = 30 Hz; nearby moving <25m = 10–15 Hz; distant/idle = 2–5 Hz or change-only; cap closest visible players per client at ~80–120, always including party/guild).
2. **Idle Character Physics Sleep:** Grounded characters with zero velocity and neutral input skip all `avian3d` spatial queries—cutting city physics CPU by ~70–80%.
3. **Dedicated Capital City Zone Server:** Major cities run on dedicated Zone Server processes isolated from surrounding quest zones.
4. **Out-of-Band Services:** Chat, Auction House, Mail, Guilds, and Bank run outside the 30 Hz simulation loop.
5. **Sanctuary Rules & District Layout:** Non-combat city rules skip combat/LOS overhead, while spreading Bank/AH/Trainers/Portals across districts reduces single-point visual density.

---

## 4. Cargo Workspace & Crate Architecture

```text
mmo/
├── Cargo.toml                      # Workspace root + shared dependency versions
├── crates/
│   ├── mmo-protocol/               # Shared lightyear protocol: IDs, replicated components, inputs, channels
│   ├── mmo-sim/                    # Shared headless Bevy + minimal avian3d spatial queries, terrain, 30 Hz controller
│   ├── mmo-storage/                # (Phase 4+) Async repository traits: InMemory / SQLite (PoC) -> PostgreSQL
│   ├── mmo-server/                 # Headless Bevy + lightyear Zone/Instance server binary (NO render/winit)
│   └── mmo-client/                 # Native desktop Bevy 3D + lightyear client (macOS, Windows, Linux)
└── docs/
    ├── ARCHITECTURE.md             # This document
    ├── NETWORK_PROTOCOL.md         # lightyear 0.31 transport, replication, AOI, and zone handoff spec
    ├── SIMULATION_AND_PHYSICS.md   # Minimal avian3d spatial queries, terrain, CSP, rollback & interpolation
    ├── PERSISTENCE_AND_SERVICES.md # mmo-storage traits, SQLite -> PostgreSQL, Redis/Valkey, fencing
    ├── topology-options/           # Archived Option 1-4 topology analysis
    └── sim-scheduling-options/     # Archived MmoSimPlugin scheduling evaluation (Accepted: Option A SimSet)
```

### Strict Dependency Rules

```mermaid
flowchart BT
    PROTO["mmo-protocol\n(IDs + lightyear protocol types)"]
    SIM["mmo-sim\n(headless Bevy + minimal avian3d)"]
    STORE["mmo-storage\n(traits + sqlite/pg)"]
    SRV["mmo-server\n(headless Bevy + lightyear server)"]
    CLI["mmo-client\n(Bevy 3D + lightyear client)"]

    SIM --> PROTO
    STORE --> PROTO
    SRV --> SIM
    SRV --> STORE
    CLI --> SIM
```

- `mmo-sim` and `mmo-server` **never** pull in `bevy_render`, `bevy_winit`, or GPU dependencies.
- `mmo-client` and `mmo-server` never depend on each other; they share wire types via `mmo-protocol` and physics/terrain logic via `mmo-sim`.

---

## 5. Evolutionary Path: PoC to Production

| Layer | Phase 1–3 (Tech PoC) | Phase 4–5 (MMO Foundation) | Phase 6+ (Production Realm) |
| :--- | :--- | :--- | :--- |
| **Topology** | 1 `mmo-server` (`ZoneId(1)`) + N `mmo-client`s | Coordinator + 2 `mmo-server` zones with border corridor handoff | Auth/Coordinator + N Zone Servers + dynamic Instance Servers |
| **Networking** | `lightyear 0.31` (binary delta replication, CSP/rollback, interpolation, `LinkConditioner`) | + 2D spatial grid & dynamic priority/rate-decaying AOI | + Signed production tokens, TLS/QUIC edge hardening, NATS/Redis bus |
| **Simulation** | Shared `mmo-sim` (minimal `avian3d` spatial queries, 30 Hz tick, idle sleep, geometric shapes) | + 100+ headless bot load benchmark | + Classic WoW combat/GCD/auras, NPC AI, baked terrain/WMO assets |
| **Persistence** | Ephemeral in-memory | `mmo-storage` trait + SQLite persistence across reconnects | PostgreSQL ACID store + async outbox + Redis/Valkey |

---

## 6. Deep-Dive Specifications
- [NETWORK_PROTOCOL.md](./NETWORK_PROTOCOL.md) — `lightyear 0.31` channels, replicated components, AOI priority budgeting, and zone handoff
- [SIMULATION_AND_PHYSICS.md](./SIMULATION_AND_PHYSICS.md) — Minimal `avian3d` spatial queries, kinematic capsule controller, CSP/rollback, and interpolation
- [PERSISTENCE_AND_SERVICES.md](./PERSISTENCE_AND_SERVICES.md) — `mmo-storage` traits, SQLite → PostgreSQL migration, and `OwnershipEpoch` fencing
- [sim-scheduling-options/README.md](./sim-scheduling-options/README.md) — `MmoSimPlugin` scheduling options (Accepted: Option A `SimSet`, ADR-013)
