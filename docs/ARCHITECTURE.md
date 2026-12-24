# Goal Technical Architecture

## 1. Vision & Design Principles

This project is a **Classic WoW–inspired MMORPG** with both server and client written in **Rust** using the **Bevy** game engine (`0.20`) and **`avian3d`** (`0.8`) physics, targeting native desktop clients (macOS, Windows, Linux).

Our architecture follows six core principles:

1. **Classic Feel, Modern Internals:** Deliver tight-knit ~2,000–5,000 CCU realm communities, seamless continent exploration, and instanced dungeons/raids—built with modern Rust safety, Bevy ECS parallelism, and QUIC networking.
2. **Server Authority First:** The server is the sole authority for movement, collision, combat, economy, and progression. Clients predict locally for responsiveness and reconcile against authoritative snapshots.
3. **Shared Deterministic Simulation:** Movement, character physics, and world collision live in a shared headless crate (`mmo-sim`) compiled identically into both the server and client so prediction and authority stay tightly aligned.
4. **Horizontal Physics Scalability:** Full `avian3d` simulation is partitioned across **Static Zone Servers** and **Dedicated Instance Servers**, ensuring each physics world stays well within its fixed tick budget.
5. **Evolutionary Abstractions (No Throwaway Rewrites):** The PoC starts lean—single server process, human-readable JSON messages, SQLite/in-memory storage—behind clean crate and trait boundaries (`Transport`, `Codec`, `Storage`, `ZoneId`) that evolve directly into the distributed target topology.
6. **Headless-First Testability:** Every server and simulation system runs headless with deterministic tests and automated bot/load harnesses—no GPU or windowing required in CI.

---

## 2. Target System Topology (Realm-Based Distributed Zones)

Each **Realm** supports **~2,000–5,000+ concurrent players** via a stateless Gateway tier, static Zone Servers for seamless continents, ephemeral Instance Servers for dungeons/raids/battlegrounds, and out-of-band Realm Services.

```mermaid
flowchart TB
    subgraph Clients["Native Desktop Clients (macOS / Windows / Linux)"]
        C1["Bevy Client\n(Render + avian3d CSP)"]
        C2["Bevy Client\n(Render + avian3d CSP)"]
    end

    subgraph Edge["Edge Tier"]
        GW["Gateway Fleet\n(QUIC / quinn Termination,\nAuth Token Check, Session Routing)"]
    end

    subgraph RealmServices["Realm Services (Out-of-Band)"]
        AUTH["Auth & Character Service"]
        SOCIAL["Social Service\n(Chat, Party, Guild, Mail, AH)"]
        COORD["Zone & Instance Coordinator\n(Registry, Routing, Fencing)"]
    end

    subgraph Simulation["Simulation Tier (Headless Bevy + avian3d)"]
        subgraph Continent["Seamless Continent"]
            ZA["Zone A Server\n(e.g. Forest)"]
            ZB["Zone B Server\n(e.g. Plains)"]
            ZA <-- "Border Ghost Sync &\nEntity Handoff" --> ZB
        end
        INST1["Instance Server 1\n(Dungeon / Raid)"]
        INSTN["Instance Server N\n(Battleground)"]
    end

    subgraph Data["Data & Messaging Tier"]
        BUS["Internal Message Bus\n(Redis/Valkey Streams or NATS)"]
        REDIS[("Redis / Valkey\n(Sessions, Presence, Leases)")]
        PG[("PostgreSQL\n(ACID Source of Truth)")]
    end

    C1 -- "QUIC (Streams + Datagrams)" --> GW
    C2 -- "QUIC (Streams + Datagrams)" --> GW

    GW --> AUTH
    GW --> SOCIAL
    GW --> ZA
    GW --> ZB
    GW --> INST1
    GW --> INSTN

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
    GW --> REDIS
```

### Component Responsibilities

| Component | Runtime | Responsibilities |
| :--- | :--- | :--- |
| **Desktop Client (`mmo-client`)** | Bevy 3D + `avian3d` + `quinn` | Rendering, audio, input capture, local movement prediction & reconciliation, remote entity interpolation, UI. Maintains **one** persistent QUIC connection to a Gateway. |
| **Gateway (`mmo-gateway`)** | Async Rust (`tokio` + `quinn`) | TLS/QUIC termination, rate limiting, session validation, packet codec translation (if needed), transparent routing of client traffic to the player's current Zone/Instance server and Realm Services. |
| **Zone Server (`mmo-zone`)** | Headless Bevy + `avian3d` | Authoritative simulation of one static open-world zone at fixed tick rate (30 Hz): movement, physics, spatial AOI culling, NPCs, combat, border ghost sync, and entity handoff. |
| **Instance Server (`mmo-zone --mode=instance`)** | Headless Bevy + `avian3d` | Same binary/engine as Zone Server, spawned dynamically per dungeon/raid/battleground lifecycle; shut down when empty. |
| **Auth & Character Service** | Async Rust + `mmo-storage` | Login, session token issuance, realm list, character creation/deletion/selection. |
| **Social & Economy Services** | Async Rust + `mmo-storage` | Cross-zone systems that must outlive zone hops: whispers, global/guild/party chat, party/raid rosters, guild state, mail, auction house. |
| **Zone & Instance Coordinator** | Async Rust + Redis/Valkey | Tracks zone ownership, active instance registry, monotonic fencing epochs for entity leases, and health/failover routing. |

---

## 3. Distributed Zone Mechanics

Static zones are partitioned along **natural geographic chokepoints** (mountain passes, bridges, rivers, city gates) so cross-border traffic and combat interactions stay minimal.

### Core Invariants
- **Single Authority:** At any instant, every entity has **exactly one** authoritative Zone Server holding a monotonically increasing `OwnershipEpoch` (fencing token). Two zones never simultaneously simulate physics or mutate persistence for the same character.
- **Border Overlap Band (Ghost Entities):** Each zone defines an outer border margin (e.g., 60m). Entities inside the band are replicated as read-only **ghost entities** (transform, velocity, facing, visual state) to the adjacent zone so players approaching a border see neighbors seamlessly before crossing.
- **Hysteresis Handoff:** Ownership transfer triggers only after a player crosses the geometric boundary by a hysteresis buffer (e.g., +8m), preventing ping-pong handoffs when strafing along a zone line.

### Seamless Handoff Sequence

```mermaid
sequenceDiagram
    participant C as Client
    participant GW as Gateway
    participant ZA as Zone A (Old Authority)
    participant ZB as Zone B (New Authority)

    Note over ZA,ZB: Player approaches border; ZA streams read-only ghost to ZB
    Note over ZA: Player crosses border + 8m hysteresis
    ZA->>ZB: HandoffRequest(EntitySnapshot, epoch+1)
    ZB->>ZB: Spawn authoritative entity, take ownership
    ZB-->>ZA: HandoffAck(entity_id, epoch+1)
    ZA->>GW: UpdateRoute(session_id -> Zone B, epoch+1)
    ZA->>ZA: Convert local entity to read-only ghost
    GW->>ZB: Forward subsequent client InputFrames
    ZB-->>GW: Authoritative WorldSnapshots
    GW-->>C: Seamless snapshots (no disconnect / no load screen)
```

### Cross-Border Edge Cases
- **NPCs & Leashing:** Open-world NPCs leash before leaving their home zone's extended border; they never migrate authority across zones.
- **Dungeons & Continents (Portal Handoff):** Entering an instance or crossing between continents uses an explicit atomic **portal transfer** (save/freeze → spawn in target → client loading screen → resume) rather than live border ghosting.
- **Crash Isolation:** If Zone B restarts, the Gateway holds or gracefully informs only players in Zone B; players in Zone A and instances continue unaffected.

---

## 4. Cargo Workspace & Crate Architecture

To keep build times fast, enforce architectural boundaries at compile time, and support headless servers without pulling in rendering dependencies, the repository is structured as a single Cargo workspace:

```text
mmo/
├── Cargo.toml                  # Workspace root + shared dependency versions
├── crates/
│   ├── mmo-protocol/           # Wire messages, IDs (EntityId, ZoneId, SessionId), Codec trait + JsonCodec
│   ├── mmo-sim/                # Shared headless Bevy + avian3d physics, character controller, terrain, tick math
│   ├── mmo-net/                # QUIC (quinn) transport abstraction (reliable streams + unreliable datagrams)
│   ├── mmo-storage/            # Repository traits (CharacterStore, AccountStore), InMemory & SQLite (PoC) -> Postgres
│   ├── mmo-server/             # Headless Zone/World server binary (PoC single-node -> Zone & Instance Server)
│   ├── mmo-gateway/            # (Phase 6+) Edge QUIC proxy & session router to Zone/Instance servers
│   └── mmo-client/             # Native desktop Bevy 3D client (rendering, camera, CSP/reconciliation, interpolation)
└── docs/
    ├── ARCHITECTURE.md         # This document
    ├── NETWORK_PROTOCOL.md     # QUIC channels, JSON schemas, future binary codec, AOI
    ├── SIMULATION_AND_PHYSICS.md # Fixed timestep, avian3d controller, CSP, reconciliation, interpolation
    ├── PERSISTENCE_AND_SERVICES.md # Storage traits, SQLite -> PostgreSQL, Redis/Valkey, fencing
    └── topology-options/       # Archived decision analysis for server topology
```

### Strict Dependency Rules

```mermaid
flowchart BT
    PROTO["mmo-protocol\n(pure data + serde + Codec)"]
    SIM["mmo-sim\n(bevy minimal + avian3d)"]
    NET["mmo-net\n(quinn + tokio)"]
    STORE["mmo-storage\n(traits + sqlite/pg)"]
    SRV["mmo-server\n(headless Bevy bin)"]
    GW["mmo-gateway\n(async proxy bin)"]
    CLI["mmo-client\n(Bevy 3D render bin)"]

    SIM --> PROTO
    NET --> PROTO
    STORE --> PROTO
    SRV --> SIM
    SRV --> NET
    SRV --> STORE
    GW --> NET
    CLI --> SIM
    CLI --> NET
```

- `mmo-protocol` has **no** Bevy, `avian3d`, `quinn`, or database dependencies (only lightweight math/types + `serde`).
- `mmo-sim` depends only on headless Bevy (`default-features = false` + minimal ECS/transform/time plugins) and `avian3d`—**never** rendering, windowing, audio, or networking.
- `mmo-client` and `mmo-server` never depend on each other; they communicate exclusively through `mmo-protocol` + `mmo-net` and share gameplay rules via `mmo-sim`.

---

## 5. Evolutionary Path: PoC to Production

The architecture is intentionally designed so the **initial PoC** requires minimal infrastructure while exercising the exact core patterns needed at full scale:

| Layer | Phase 1–4 (Tech PoC) | Phase 5–6 (MMO Foundation) | Phase 7+ (Production Realm) |
| :--- | :--- | :--- | :--- |
| **Topology** | 1 `mmo-server` (single `ZoneId(1)`) + N `mmo-client`s | `mmo-gateway` + 2 `mmo-server` zones with border handoff | Gateway fleet + N Zone Servers + dynamic Instance Servers |
| **Transport** | QUIC (`quinn`) with self-signed dev cert | QUIC (`quinn`) with Gateway termination | QUIC (`quinn`) with CA TLS certs + DDoS/rate-limit edge |
| **Wire Codec** | `JsonCodec` (`serde_json`, human-readable) | `JsonCodec` + protocol versioning & metrics | Binary delta codec (`postcard`/bit-packed quantized state) |
| **Simulation** | Shared `mmo-sim` (`avian3d` 30 Hz fixed tick, geometric shapes, simple heightfield) | + 2D Grid Spatial AOI + headless bot load harness | + Classic WoW combat/GCD/auras, NPC AI, navmesh/assets |
| **Persistence** | Ephemeral in-memory | `mmo-storage` trait + SQLite persistence across reconnects | PostgreSQL ACID store + async outbox + Redis/Valkey |

---

## 6. Cross-Cutting Concerns

- **Security & Anti-Cheat:** Never trust client transforms. Clients send intentions (`InputFrame`: move axes, yaw, jump, flags); the server simulates velocity/position in `avian3d`. All QUIC connections are TLS-encrypted by default. Rate-limit per-connection datagrams and stream allocations at the edge.
- **Observability:** Structured logging via `tracing` across all binaries. Every Zone Server exports core loop metrics: fixed-tick duration (p50/p95/p99), `avian3d` step time, active entity count, ghost count, and outgoing bytes/sec per client.
- **Deep-Dive Specifications:**
  - [NETWORK_PROTOCOL.md](./NETWORK_PROTOCOL.md) — QUIC framing, JSON message schemas, codec evolution, and spatial AOI
  - [SIMULATION_AND_PHYSICS.md](./SIMULATION_AND_PHYSICS.md) — `avian3d` character controller, terrain sharing, CSP, reconciliation, and interpolation
  - [PERSISTENCE_AND_SERVICES.md](./PERSISTENCE_AND_SERVICES.md) — `mmo-storage` traits, SQLite → PostgreSQL migration, and fencing tokens
