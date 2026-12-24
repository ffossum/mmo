# Option 4: Dynamic Spatial Meshing / Multi-Node Sharding (10k+ CCU)

## Overview

The entire open world is treated as a continuous coordinate space dynamically subdivided (via quadtree, octree, or Voronoi cells) across an elastic fleet of simulation workers. As player density shifts, regions split into smaller cells or merge back together at runtime, with continuous ghost-entity replication across every active cell boundary.

```mermaid
flowchart LR
    Clients["Bevy Clients"] -- "QUIC (quinn)" --> GWs["Gateway Fleet"]
    GWs --> MeshCtrl["Spatial Mesh Coordinator\n(Dynamic Split / Merge)"]
    GWs --> W1["Cell Worker 1\n(Dynamic Bounds)"]
    GWs --> W2["Cell Worker 2\n(Dynamic Bounds)"]
    GWs --> W3["Cell Worker 3\n(Dynamic Bounds)"]
    W1 <-- "Continuous Ghost\nState & Physics Sync" --> W2
    W2 <-- "Continuous Ghost\nState & Physics Sync" --> W3
    W1 <-- "Continuous Ghost\nState & Physics Sync" --> W3
    W1 --> DB[("Distributed Persistence")]
    W2 --> DB
    W3 --> DB
```

## How It Works

- **Dynamic Load Balancing:** A mesh coordinator monitors entity density and CPU tick time across the world. If 800 players gather in a single valley for a world boss, the coordinator dynamically splits that region into 4 smaller cells across 4 worker nodes. When the crowd disperses, the cells merge back into 1.
- **Continuous Boundary Ghosting:** Because boundaries can appear *anywhere*—right in the middle of a crowded town square or a boss fight—adjacent workers must continuously exchange ghost copies of entities, active abilities, AoE zones, and physics colliders across arbitrary moving borders.
- **Distributed Interest Management:** Gateways subscribe to whichever set of cells overlap each player's visibility radius and stitch updates together into one seamless stream.
- **Distributed Combat & Transactions:** Spells, knockbacks, AoE damage, and loot drops frequently cross cell boundaries, requiring distributed command routing, deterministic conflict resolution, and careful locking or actor-style message passing.

## Pros

- **Massive single-shard capacity:** Can theoretically scale a single seamless world to 10,000+ concurrent players without artificial realms or layering.
- **Elastic hotspot handling:** Automatically subdivides crowded world events without manual map partitioning.
- **Fault resilience:** Worker nodes are stateless/ephemeral in principle; surviving nodes can absorb cells if a worker crashes (assuming fast state checkpointing).

## Cons

- **Extreme engineering complexity:** Distributed spatial meshing is a multi-year systems-engineering project on its own—even well-funded studios (SpatialOS/Improbable, Star Citizen Server Meshing, Ashes of Creation) spend years stabilizing it.
- **Severe friction with `avian3d`:** Full physics engines assume a coherent local world. Synchronizing `avian3d` rigid bodies, character controllers, knockbacks, and continuous collision queries across *moving* cell borders mid-combat causes notorious jitter, tunneling, and desync edge cases.
- **Doesn't actually fit Classic WoW's social design:** Classic WoW thrives on tight-knit **realm communities** (~2k–5k players where you recognize guilds and rivals), not 50,000-player anonymous megaservers.
- **Hardest to debug, test, and operate:** Non-deterministic race conditions across dynamic splits/merges, split-brain authority bugs, and complex observability requirements.

## Scaling Profile

- **Ceiling:** 10,000+ CCU in one continuous shard (though even here, bandwidth/client rendering eventually caps how many players can stand in a single 50m radius).
- **Bottleneck:** Inter-node ghost synchronization bandwidth, coordination latency during splits/merges, and client-side rendering/network fan-out in ultra-dense crowds.

## Evolution from PoC

- Requires building a custom distributed ECS / spatial-authority runtime (actor model or deterministic replicated world layer) rather than simply running independent Bevy zone processes. Very difficult to retrofit cleanly from a simple PoC without a major architectural rewrite.

## Best For

- Projects where **massive single-shard scale (10k+ players in one world)** is the primary technical and product differentiator, backed by a dedicated distributed-systems engineering team. Generally **not recommended** for a Classic WoW–inspired Rust/Bevy game using `avian3d`.
