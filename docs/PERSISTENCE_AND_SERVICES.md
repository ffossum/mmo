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

### Backends Across Phases

| Phase | Backend Implementation | Purpose |
| :--- | :--- | :--- |
| **Phase 1–4 (Core Movement PoC)** | `InMemoryStore` | Zero external dependencies; instant unit & integration tests |
| **Phase 5 (Persistence Validation)** | `SqliteStore` (via `sqlx`, embedded local file) | Real SQL migrations, ACID persistence across server restarts, zero Docker setup for local dev |
| **Phase 7+ (Production Realm)** | `PostgresStore` (via `sqlx`) + `Redis / Valkey` | Production ACID source of truth + ephemeral cluster coordination |

---

## 2. Production Data Architecture

### PostgreSQL (ACID Source of Truth)
Owns all durable state where consistency and anti-duplication matter:
- **Accounts & Credentials:** Account ID, Argon2 password hashes / OAuth links, bans/flags.
- **Characters:** Character ID, account ownership, name (unique per realm), appearance/archetype, last authoritative `zone_id`, `(x, y, z, yaw)`, level/stats, `ownership_epoch`.
- **Economy & Inventory (Future):** Bags, items, currency, mail attachments, auction listings—always mutated inside explicit database transactions so crashes or zone transfers can **never** duplicate or delete items.

### Redis / Valkey (Ephemeral Real-Time State)
Owns fast, non-durable coordination data:
- **Active Sessions:** `session_token -> account_id, gateway_id, active_zone_id`.
- **Zone & Instance Registry:** Live map of `zone_id -> internal_addr, load_metrics, heartbeat_ttl`.
- **Ownership Leases / Fencing:** Fast verification of the current `OwnershipEpoch` during zone handoffs.
- **Pub/Sub & Streams:** Low-latency cross-zone chat, party updates, and social presence.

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
- **Periodic Checkpoints:** Dirty characters are flushed asynchronously on a staggered timer (e.g., every 30–60 seconds) on background `tokio` tasks.
- **Event-Driven Saves:** Critical transitions—logout, zone handoff, trade completion, loot acquisition—trigger an immediate async transactional save with confirmation before releasing ownership.
- **Graceful Shutdown:** On `SIGTERM`, a Zone Server pauses new inputs, flushes all dirty characters to storage, and acknowledges shutdown cleanly.

---

## 5. Out-of-Band Realm Services (Post-PoC)

Systems that span zones or survive zone restarts live outside `mmo-zone`:
- **Auth & Character Service:** Validates login credentials, issues signed short-lived Gateway session tokens, serves character lists, and places newly entering players onto their last saved `zone_id`.
- **Social Service:** Manages channels (Say/Zone routed via Zone; Whisper/Party/Raid/Guild routed via Social), friend lists, and online presence across the whole realm.
- **Economy Service:** Handles mail and Auction House asynchronously via PostgreSQL transactions so items safely cross zone boundaries without locking simulation servers.
