# Server Topology Options Comparison

This directory compares four candidate **Goal Server Topologies** for a Classic WoW–inspired MMORPG built in **Rust + Bevy + `avian3d`**, using **QUIC (`quinn`)** transport and a trait-abstracted storage layer (SQLite/in-memory for PoC → PostgreSQL for production).

> **Note:** Regardless of which goal topology is chosen, the **initial PoC** can begin with a single-process or minimal two-binary setup (`client` + `server`) as long as the crate boundaries and protocol abstractions align with the target topology.

## Detailed Option Files

1. [option-1-monolithic.md](./option-1-monolithic.md) — **Single Monolithic World Server** (~100–500 CCU)
2. [option-2-continent-and-instances.md](./option-2-continent-and-instances.md) — **Per-Continent Servers + Dedicated Instance Servers** (~1k–3k CCU per realm)
3. [option-3-distributed-zones.md](./option-3-distributed-zones.md) — **Realm-Based Distributed Zones + Instance Servers** (~2k–5k+ CCU per realm)
4. [option-4-dynamic-spatial-meshing.md](./option-4-dynamic-spatial-meshing.md) — **Dynamic Spatial Meshing / Multi-Node Sharding** (10k+ CCU)

## Side-by-Side Comparison

| Dimension | Option 1: Monolithic | Option 2: Continents + Instances | Option 3: Distributed Zones + Instances | Option 4: Dynamic Spatial Meshing |
| :--- | :--- | :--- | :--- | :--- |
| **Target CCU / Realm** | ~100–500 | ~1,000–3,000 | ~2,000–5,000+ | 10,000+ (single shard) |
| **`avian3d` Physics Scaling** | Single physics world (bottlenecks early) | Isolated per continent & per dungeon instance | Isolated per zone & per dungeon instance (strong horizontal scaling) | Distributed across dynamic cell borders (very hard with `avian3d`) |
| **Seamless World Feel** | Fully seamless (one process) | Seamless per continent; loading screen between continents & dungeons (authentic Classic WoW) | Fully seamless across zones within a continent; loading screen for continents & dungeons | Fully seamless everywhere |
| **Cross-Server Transitions** | None | Explicit portals / boats / dungeon entrances only (atomic handoff during load screen) | Live border handoff + ghost visibility across zone lines + portal handoff for dungeons | Continuous dynamic handoff + ghost replication on moving boundaries |
| **Fault Isolation** | None (1 crash = whole server down) | High (dungeon crash won't affect open world; continent crash isolated) | Very high (1 zone crash only affects players in that zone) | High fault tolerance, but complex split-brain/recovery modes |
| **Engineering Complexity** | Low | Medium | Medium-High | Very High |
| **Best Fit** | Small private server / co-op RPG | Authentic Classic WoW realm with clean, practical engineering | Modern production MMO scaling well with full `avian3d` physics | Mega-scale single-shard worlds (EVE/SpatialOS-style) |

## Summary Recommendation

- Choose **Option 3 (Distributed Zones + Instances)** if you want the **true modern production MMO architecture** that scales `avian3d` cleanly across busy continents while keeping a Classic WoW realm identity.
- Choose **Option 2 (Per-Continent + Instances)** if you want **authentic Classic WoW realm scale** while intentionally avoiding cross-border ghost entities and live zone handoffs (transitions happen only at portals, continents, and dungeon entrances).
- Both Option 2 and Option 3 share the same **Gateway + Auth/Social + World/Instance** foundation—meaning you can even start on Option 2's portal-only transitions and split a hot continent into Option 3's distributed zones later if needed.
