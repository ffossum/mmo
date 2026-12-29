# Persistence & Backend Services Specification

## 1. Storage Abstraction (`mmo-storage`)

Game services and Zone Servers **never** embed raw SQL or depend directly on a specific database driver. All persistence flows through async repository traits defined in `mmo-storage`:

```rust
#[async_trait]
pub trait CharacterRepository: Send + Sync + 'static {
    async fn load_character(&self, id: CharacterId) -> Result<Option<CharacterRecord>, StorageError>;
    async fn save_character_state(
        &self,
        id: CharacterId,
        expected_epoch: OwnershipEpoch,
        state: &CharacterSaveState,
    ) -> Result<(), StorageError>;
    async fn create_character(&self, new_char: NewCharacter) -> Result<CharacterRecord, StorageError>;
}
```

### Backends Across Phases (ADR-015)

| Phase | Backend Implementation | Purpose |
| :--- | :--- | :--- |
| **Phase 1–7 (PoC, Combat, Platforms, NavMesh & Inventory)** | Ephemeral in-memory (keyed by `CharacterId` from Phase 4) | Zero database/migration friction while iterating on physics, networking, combat, moving platforms, NPCs, and inventory data shapes |
| **Phase 8+ (Persistence & AOI)** | `InMemoryStore` + `PostgresStore` (via `sqlx` PostgreSQL) | `InMemoryStore` powers fast zero-infra tests and quick local runs without `DATABASE_URL`; `PostgresStore` persists the real Phase 4–7 character/inventory/transport-fallback state with real ACID migrations, row-level locking, and multi-process `OwnershipEpoch` fencing |
| **Phase 9+ (Multi-Zone & Production Realm)** | `PostgresStore` + **Single Real-Time Broker (TBD: Valkey or NATS)** | Adds ephemeral cluster coordination (sessions, presence, zone registry, border ghost pub/sub) alongside PostgreSQL |

---

## 2. Production Data Architecture (2 Core Systems Max)

To keep operations and failure modes lean, production backend infrastructure is capped at **PostgreSQL + one real-time broker**:

### PostgreSQL (ACID Source of Truth)
Owns all durable state where consistency and anti-duplication matter:
- **Accounts (`accounts`):** `AccountId` PK, credentials/auth identity, flags/status (introduced cleanly in the initial Phase 8 schema so Auth & Character Select require zero schema rewrites later).
- **Characters (`characters`):** `CharacterId` PK, `account_id` FK, unique realm `name`, appearance/archetype, last authoritative `zone_id`, zone-local `(pos_x, pos_y, pos_z, yaw)`, `ownership_epoch`, and future stats/progression.
- **Economy & Inventory (Future):** Bags, items, currency, mail attachments, auction listings—always mutated inside explicit database transactions so crashes or zone transfers can **never** duplicate or delete items.

### Single Real-Time Broker (TBD: Valkey or NATS)
When multi-zone and cross-zone services are introduced (Phase 9+), a single real-time broker will handle fast, non-durable coordination data—exact choice deferred until needed (strong candidate options: **Valkey** or **NATS with JetStream/KV**):
- **Active Sessions & Zone/Instance Registry:** Live map of active sessions and `zone_id -> addr, health, load`.
- **Ownership Leases / Fencing:** Fast verification of current `OwnershipEpoch` during zone handoffs.
- **Pub/Sub & Event Streams:** Low-latency border ghost replication, cross-zone chat, party updates, and social presence.

---

## 3. Anti-Duplication & Ownership Fencing

In a distributed-zone MMO, the most dangerous failure mode is a stalled or partitioned Zone Server writing stale character state *after* another Zone Server has already taken ownership (split-brain save / item duplication).

We prevent this with **Monotonic Fencing Tokens (`OwnershipEpoch`)**:
1. Every character record stores an integer `ownership_epoch`.
2. Whenever a Zone Server claims authority over a character (on login or zone handoff), it increments `ownership_epoch` atomically.
3. Every `save_character_state` query executes a conditional update:
   ```sql
   UPDATE characters
   SET zone_id = $1, pos_x = $2, pos_y = $3, pos_z = $4, yaw = $5, updated_at = NOW()
   WHERE id = $6 AND ownership_epoch = $7;
   ```
4. If `rows_affected == 0`, the write is rejected as `StorageError::StaleOwnership`, immediately alerting the stale Zone Server to drop the entity without corrupting the database.

---

## 4. Async Save Strategy (Keeping Ticks Non-Blocking)

Zone Servers **never** block the 30 Hz Bevy `FixedUpdate` loop on database I/O:
- **Periodic Checkpoints:** Dirty characters are flushed asynchronously on a staggered timer on background async tasks.
- **Event-Driven Saves:** Critical transitions—logout, zone handoff, trade completion, loot acquisition—trigger an immediate async transactional save with confirmation before releasing ownership.
- **Graceful Shutdown:** On `SIGTERM`, a Zone Server pauses new inputs, flushes all dirty characters to storage, and acknowledges shutdown cleanly.

---

## 5. Out-of-Band Realm Services (Phase 10+)

Systems that span zones or survive zone restarts live outside `mmo-server` (out-of-band client protocol TBD—possible options: HTTPS/JSON, gRPC, WebSockets):
- **Auth & Character Service:** Validates login credentials, serves account character lists, and issues signed short-lived `lightyear` Netcode `ConnectToken`s placing players onto their last saved `zone_id`.
- **Social Service:** Manages channels (Say/Zone via Zone; Whisper/Party/Raid/Guild via Social), friend lists, and online presence across the whole realm.
- **Economy Service:** Handles mail and Auction House asynchronously via PostgreSQL transactions so items safely cross zone boundaries without locking simulation servers.
