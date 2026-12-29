# Goal Technical Architecture

## 1. Vision & Design Principles

This project is a **Classic WoW–inspired MMORPG** with both server and client written in **Rust** using **Bevy (`0.20`)**, **`avian3d` (`0.8`)**, and **`lightyear` (`0.31`)**, targeting native desktop clients (macOS, Windows, Linux).

Our architecture follows six core principles:

1. **Classic Single-World Feel, Modern Internals:** Deliver tight-knit ~2,000–5,000 CCU realm communities where **everyone on a realm shares one world (no zone layering)**, with seamless continent exploration and instanced dungeons/raids—built with Rust safety, Bevy ECS parallelism, and battle-tested networking (`lightyear`).
2. **Server Authority First:** The server is the sole authority for movement, collision, combat, economy, and progression. Clients predict locally and reconcile smoothly against authoritative snapshots via `lightyear`.
3. **Shared Simulation (`mmo-sim`):** Movement, character physics, and world collision live in a shared headless crate (`mmo-sim`) compiled identically into both the server and client so prediction and authority stay tightly aligned.
4. **Horizontal Physics Scalability:** Server-authoritative `avian3d` spatial queries are partitioned across **Static Zone Servers** and **Dedicated Instance Servers**, with unused dynamic solver plugins disabled until needed and idle grounded characters sleeping cleanly (`set_if_neq` suppresses both physics work and network mutation traffic).
5. **Use Proven Libraries, Keep Infrastructure Lean:** Leverage `lightyear 0.31` (Netcode over UDP) for Client ↔ Zone networking, binary delta replication, CSP/rollback, interpolation, and visibility filtering—while limiting stateful backend infrastructure to **PostgreSQL + one real-time broker** (candidate options: **Valkey** or **NATS**; exact broker deferred until multi-server phases).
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
        AUTH["Auth & Character Service\n(Login, Char Select, Signed ConnectTokens)"]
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

    subgraph Data["Data & Real-Time Broker Tier (2 Core Systems Max)"]
        BROKER["Single Real-Time Broker (TBD: Valkey or NATS)\n(Pub/Sub, Presence, Zone Registry, Leases)"]
        PG[("PostgreSQL\n(ACID Source of Truth)")]
    end

    C1 -- "Out-of-Band API\n(TBD: HTTPS/JSON, gRPC, etc.)" --> AUTH
    C1 -- "lightyear Netcode / UDP" --> ZA
    C2 -- "lightyear Netcode / UDP" --> ZB
    C1 -. "Out-of-Band Social" .-> SOCIAL

    ZA <--> BROKER
    ZB <--> BROKER
    INST1 <--> BROKER
    SOCIAL <--> BROKER
    COORD <--> BROKER
    AUTH <--> BROKER

    AUTH --> PG
    SOCIAL --> PG
    ZA --> PG
    ZB --> PG
    INST1 --> PG
```

### Component Responsibilities

| Component | Runtime | Responsibilities |
| :--- | :--- | :--- |
| **Desktop Client (`mmo-client`)** | Bevy 3D + `lightyear 0.31` + `avian3d` | Rendering, audio, input capture, local movement prediction & rollback reconciliation, remote entity interpolation, UI, and seamless Zone Server handoff via signed `ConnectToken`s. |
| **Zone Server (`mmo-server`)** | Headless Bevy + `lightyear 0.31` + `avian3d` | Authoritative 30 Hz simulation of one static open-world zone: movement, spatial queries, spatial AOI visibility, NPCs, combat, border ghost sync, and entity handoff. |
| **Instance Server (`mmo-server --mode=instance`)** | Headless Bevy + `lightyear 0.31` + `avian3d` | Same engine as Zone Server, spawned dynamically per dungeon/raid/battleground lifecycle; shut down when empty. |
| **Auth & Character Service** | Async Rust + `mmo-storage` | Login, account/character management (`AccountId` → `CharacterId`), and issuance of signed short-lived `lightyear` Netcode `ConnectToken`s pointing clients at the right Zone or Instance Server. Out-of-band transport protocol TBD (possible options: HTTPS/JSON, gRPC, etc.). |
| **Social & Economy Services** | Async Rust + `mmo-storage` | Cross-zone systems kept completely off the 30 Hz zone tick: whispers, global/guild/party chat, party/raid rosters, guilds, mail, and Auction House. |
| **Zone & Instance Coordinator** | Async Rust + Real-Time Broker | Zone/instance registry, health checks, monotonic `OwnershipEpoch` fencing leases, and handoff token brokering. |

---

## 3. Distributed Zone Mechanics, Coordinates & Crowded Capital Cities

### Zone-Local Coordinates & Flexible World Geometry
- **Zone-Local `f32` Coordinates (ADR-016):** Every world position is addressed as `(ZoneId, Vec3)` relative to its zone's local origin. Within an `8 km × 8 km` zone, `f32` retains sub-millimeter precision—avoiding global-origin precision jitter without requiring `f64` physics.
- **Mesh-Capable Landscapes & Caves:** Static zone geometry is **not** locked to 2.5D heightfields. While the PoC uses a procedural heightfield (`WorldTerrainConfig`), production zones support caves, overhangs, bridges, multi-story interiors, and dungeons—either via **chunked terrain heightfields + static `Collider::trimesh` props** or by **modeling an entire landscape purely as static triangle meshes (`Collider::trimesh`) without any heightmap at all**.

### Static Zone Borders (No Cross-Border Combat)
Static zones are partitioned along **narrow non-combat geographic chokepoints** (mountain passes, city gates, bridges, transition corridors).

- **Single Authority:** Every entity has **exactly one** authoritative Zone Server holding a monotonically increasing `OwnershipEpoch` (fencing token).
- **No Cross-Border Combat:** Combat, spell casting, and NPC aggro never cross a zone boundary. Open-world NPCs leash before leaving their home zone.
- **Border Ghost Entities & Hysteresis Handoff:**
  - Entities inside the border overlap band are published as read-only ghost transforms over the real-time broker so the neighboring Zone Server spawns lightweight proxy entities into its `lightyear` visibility stream.
  - Crossing the border + hysteresis buffer triggers an atomic `OwnershipEpoch`-fenced handoff from Zone A → Zone B and issues a signed `ConnectToken` so the client seamlessly switches its `lightyear` Netcode connection to Zone B.
- **Dungeons & Continents (Portal Handoff):** Entering an instance or crossing continents uses an explicit atomic portal transfer with a loading screen.

### Scaling Crowded Capital Cities Without Layering
To keep all realm players in **one unified world** (zero layering) while supporting 300–600+ concurrent players in a major capital city:
1. **Change-Driven Idle Suppression (`set_if_neq`) + Idle Physics Sleep:** Stationary grounded characters skip `avian3d` spatial queries and do not mark `CharacterState` changed—cutting both physics CPU and replication traffic for idle city crowds near zero.
2. **Spatial AOI Visibility & Visible Cap:** Leverage `lightyear` / `bevy_replicon`'s per-client `ClientVisibility` with spatial culling and a prioritized visible-entity cap (always keeping party/guild/targets visible); introduce further update-rate throttling only if load benchmarks justify it.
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
│   ├── mmo-storage/                # (Phase 8+) Async repository traits: InMemoryStore + PostgresStore (sqlx)
│   ├── mmo-server/                 # Headless Bevy + lightyear Zone/Instance server binary (NO render/winit)
│   └── mmo-client/                 # Native desktop Bevy 3D + lightyear client (macOS, Windows, Linux)
└── docs/
    ├── ARCHITECTURE.md             # This document
    ├── NETWORK_PROTOCOL.md         # lightyear 0.31 Netcode/UDP, replication, AOI, and zone handoff spec
    ├── SIMULATION_AND_PHYSICS.md   # Minimal avian3d spatial queries, geometry, CSP/rollback & interpolation
    ├── PERSISTENCE_AND_SERVICES.md # mmo-storage traits, PostgreSQL, real-time broker options, fencing
    ├── topology-options/           # Archived Option 1-4 topology analysis
    └── sim-scheduling-options/     # Archived MmoSimPlugin scheduling evaluation (Accepted: Option A SimSet)
```

### Strict Dependency Rules

```mermaid
flowchart BT
    PROTO["mmo-protocol\n(IDs + lightyear protocol types)"]
    SIM["mmo-sim\n(headless Bevy + minimal avian3d)"]
    STORE["mmo-storage\n(traits + InMemory/Postgres)"]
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

| Layer | Phase 1–3 (Tech PoC — Done) | Phase 4–8 (Gameplay, Platforms, NavMesh, Inventory, Persistence & AOI) | Phase 9–10+ (Multi-Zone & Production Realm) |
| :--- | :--- | :--- | :--- |
| **Topology** | 1 `mmo-server` (`ZoneId(1)`) + N `mmo-client`s | 1 `mmo-server` with core combat/caves (Phase 4), zone manifests & moving platforms (Phase 5), 3D NavMesh (Phase 6), inventory/loot (Phase 7), and persistence & AOI (Phase 8) | Auth/Coordinator + N Zone Servers + dynamic Instance Servers |
| **Networking** | `lightyear 0.31` Netcode/UDP (binary delta replication, CSP/rollback, interpolation, `LinkConditioner`) | + Dev-gated auth key + combat/NPC/transport/loot replication + Spatial AOI visibility | + Signed production `ConnectToken`s, single real-time broker (Valkey or NATS), out-of-band API (TBD) |
| **Simulation** | Shared `mmo-sim` (minimal `avian3d` spatial queries, 30 Hz tick, idle sleep + `set_if_neq`, PoC heightfield) | + Action combat (ADR-018), cave/mesh `Collider::trimesh`, tick-deterministic elevators/ships, headless 3D NavMesh, 100+ bot & RTT benchmarks | + Multi-zone & cross-zone ship handoffs, instances, class kits & animations |
| **Persistence** | Ephemeral in-memory | In-memory keyed by `CharacterId` (Phases 4–7) → `mmo-storage` `InMemoryStore` + `PostgresStore` with `OwnershipEpoch` fencing (Phase 8) | `PostgresStore` + real-time broker (sessions, presence, zone registry, pub/sub) |

---

## 6. Deep-Dive Specifications
- [NETWORK_PROTOCOL.md](./NETWORK_PROTOCOL.md) — `lightyear 0.31` Netcode/UDP, replicated components, AOI visibility, and zone handoff
- [SIMULATION_AND_PHYSICS.md](./SIMULATION_AND_PHYSICS.md) — Minimal `avian3d` spatial queries, zone-local coordinates, mesh/heightfield geometry, CSP/rollback, and interpolation
- [PERSISTENCE_AND_SERVICES.md](./PERSISTENCE_AND_SERVICES.md) — `mmo-storage` traits (`InMemoryStore` + `PostgresStore`), real-time broker options, and `OwnershipEpoch` fencing
- [sim-scheduling-options/README.md](./sim-scheduling-options/README.md) — `MmoSimPlugin` scheduling options (Accepted: Option A `SimSet`, ADR-013)
