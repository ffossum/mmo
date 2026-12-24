# AGENTS.md — Repository Rules & Multi-Agent Workflow

Single source of truth for building, testing, and collaborating on this **Rust + Bevy Classic WoW–inspired MMORPG**.

## 1. Key Documentation
- `docs/ARCHITECTURE.md` — Goal technical architecture (Realm-Based Distributed Zones + Instances)
- `docs/NETWORK_PROTOCOL.md` — QUIC (`quinn`) channels, `Codec` trait, JSON v1 schemas, AOI
- `docs/SIMULATION_AND_PHYSICS.md` — Shared `mmo-sim`, `avian3d` character controller, CSP, reconciliation, interpolation
- `docs/PERSISTENCE_AND_SERVICES.md` — `mmo-storage` traits, SQLite → PostgreSQL, fencing tokens
- `PLAN.md` — Sequential roadmap with exact "Definition of Done" commands per phase
- `TASKS.md` — Active checklist, blockers, and handoff notes for the **current phase only**
- `DECISION_LOG.md` — Immutable record of architectural decisions; read before proposing structural changes

## 2. Session Workflow
1. **Start of session:** Read `AGENTS.md`, `TASKS.md`, and the active phase in `PLAN.md` before writing code. Read relevant `docs/*.md` specs for the crates you touch.
2. **During session:** Stay scoped to the active phase in `TASKS.md`. Record non-obvious architectural choices in `DECISION_LOG.md` before or as you make them.
3. **End of session:** Run required verification commands, then update `TASKS.md` with completed checkboxes, verified test results, and a 2–3 bullet handoff summary for the next agent.
4. **Phase completion:** When every Definition of Done check passes, collapse finished tasks into a single checked-off phase in `PLAN.md` and reset `TASKS.md` for the next phase.

## 3. Target Workspace Layout & Dependency Boundaries
```text
crates/
  mmo-protocol/  # Pure wire types, IDs, Codec trait + JsonCodec (NO Bevy/quinn/DB deps)
  mmo-sim/       # Shared headless Bevy (minimal) + avian3d physics, terrain, 30 Hz step (NO render/net)
  mmo-net/       # QUIC (quinn) transport over tokio (streams + datagrams) + async<->Bevy bridge
  mmo-storage/   # Async repository traits + InMemory / SQLite (PoC) -> Postgres
  mmo-server/    # Headless Bevy Zone/World server binary (must compile without GPU/windowing)
  mmo-gateway/   # (Phase 6+) Edge QUIC proxy & session router
  mmo-client/    # Native desktop Bevy 3D client (macOS, Windows, Linux)
```

## 4. Non-Negotiable Architectural Invariants
- **Server authority:** Clients send `InputCommand`s, never authoritative transforms. All gameplay truth lives on the server.
- **Single physics source of truth:** Movement, collision, and terrain geometry live in `mmo-sim` and run identically on server and client at `30 Hz` `FixedUpdate`. Never duplicate physics math in `mmo-client` or `mmo-server`.
- **Headless server:** `mmo-sim` and `mmo-server` must never pull in `bevy_render`, `bevy_winit`, or GPU dependencies.
- **Codec agnosticism:** Gameplay and transport code must use the `Codec` trait (starting with `JsonCodec` in PoC), never hardcode `serde_json` outside `mmo-protocol`.
- **Storage abstraction:** Never embed raw SQL or DB driver types outside `mmo-storage`. All character saves must respect `OwnershipEpoch` fencing.
- **Non-blocking tick loop:** Network I/O and storage I/O must run asynchronously on `tokio` tasks and communicate with Bevy ECS via bounded channels.

## 5. Toolchain & Verification Commands
- **Target Stack:** Rust stable (`rustc 1.100+`), Bevy `0.20`, `avian3d` `0.8`, `quinn` `0.11`.
- **Format check:** `cargo fmt --all -- --check`
- **Lint (zero warnings):** `cargo clippy --workspace --all-targets -- -D warnings`
- **Build workspace:** `cargo check --workspace --all-targets`
- **Run all tests:** `cargo test --workspace`
- **Verify headless server build:** `cargo check -p mmo-server`
- **Run local PoC (Phase 3+):**
  - Server: `cargo run -p mmo-server`
  - Client: `cargo run -p mmo-client`

## 6. Coding Conventions
- Prefer small, focused modules and pure functions for simulation/reconciliation logic so unit tests run fast without networking or graphics.
- Keep `AGENTS.md` strictly **under 150 lines**.
- Do not add new workspace dependencies without noting the rationale in `DECISION_LOG.md` if it introduces an architectural commitment.
- Never silently skip failing tests or suppress clippy warnings without an explicit `// SAFETY:` or `// REASON:` comment.
