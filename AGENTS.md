# AGENTS.md — Repository Rules & Multi-Agent Workflow

Single source of truth for building, testing, and collaborating on this **Rust + Bevy Classic WoW–inspired MMORPG**.

## 1. Key Documentation
- `docs/ARCHITECTURE.md` — Goal technical architecture (Realm-Based Distributed Zones + Instances, no layering, no cross-border combat)
- `docs/NETWORK_PROTOCOL.md` — `lightyear 0.31` transport, shared protocol, dynamic priority AOI, zone handoff
- `docs/SIMULATION_AND_PHYSICS.md` — Shared `mmo-sim`, minimal `avian3d` spatial queries, CSP/rollback, interpolation
- `docs/PERSISTENCE_AND_SERVICES.md` — `mmo-storage` traits, `InMemoryStore` + PostgreSQL, fencing tokens
- `docs/ASSET_PIPELINE.md` — External source art, Git LFS prepared `.glb`s, headless `.col.glb` trimesh loading (ADR-019)
- `docs/sim-scheduling-options/README.md` — `MmoSimPlugin` scheduling options (Accepted: Option A `SimSet`, ADR-013)
- `PLAN.md` — Sequential roadmap with exact "Definition of Done" commands per phase
- `TASKS.md` — Active checklist, blockers, and handoff notes for the **current phase only**
- `DECISION_LOG.md` — Immutable record of architectural decisions; read before proposing structural changes

## 2. Session Workflow
1. **Start of session:** Read `AGENTS.md`, `TASKS.md`, and the active phase in `PLAN.md` before writing code. Read relevant `docs/*.md` specs for the crates you touch.
2. **During session:** Stay scoped to the active phase in `TASKS.md`. Keep `PLAN.md` high-level; investigate concrete implementation details and record them in `TASKS.md` only when a phase begins. Record non-obvious architectural choices in `DECISION_LOG.md` before or as you make them.
3. **End of session:** Run required verification commands, then update `TASKS.md` with completed checkboxes, verified test results, and a 2–3 bullet handoff summary for the next agent.
4. **Phase completion:** When every Definition of Done check passes, collapse finished tasks into a single checked-off phase in `PLAN.md` and reset `TASKS.md` for the next phase.

## 3. Target Workspace Layout & Dependency Boundaries
```text
crates/
  mmo-protocol/  # Domain IDs + shared lightyear 0.31 replicated components, inputs, channels
  mmo-sim/       # Shared headless Bevy + minimal avian3d spatial queries, terrain, 30 Hz step (NO render)
  mmo-storage/   # (Phase 8+) Async repository traits + InMemoryStore + PostgresStore (sqlx)
  mmo-server/    # Headless Bevy + lightyear Zone/Instance server binary (NO render/winit)
  mmo-client/    # Native desktop Bevy 3D + lightyear client (macOS, Windows, Linux)
```

## 4. Non-Negotiable Architectural Invariants
- **Server authority:** Clients send `InputCommand`s, never authoritative transforms. All gameplay truth lives on the server.
- **Single physics source of truth:** Movement, collision, and terrain geometry live in `mmo-sim` and run identically on server and client at `30 Hz` `FixedUpdate`. Never duplicate physics math in `mmo-client` or `mmo-server`.
- **Zone-local coordinates & mesh-capable geometry:** World positions are zone-local `f32` (`(ZoneId, Vec3)`). Terrain/level geometry must support caves, overhangs, and full static-mesh landscapes (`Collider::trimesh`) without assuming a single heightmap (ADR-016).
- **Headless server:** `mmo-sim` and `mmo-server` must never pull in `bevy_render`, `bevy_winit`, or GPU dependencies.
- **Minimal `avian3d` plugins:** Keep unused dynamic physics plugins deactivated in `mmo-sim` until dynamic bodies are explicitly needed (ADR-012).
- **Portability:** Support macOS, Linux, and Windows (including WSL2 Linux server + native Windows MSVC client via `cargo-xwin`) without aiming for cross-platform bitwise determinism; never introduce OS-specific crates or platform-only APIs.
- **No zone layering & no cross-border combat:** Realm players share one world (scale crowded capitals via AOI + idle sleep + `set_if_neq` change-detection hygiene); zone borders are non-combat corridors (ADR-011, ADR-016).
- **Storage abstraction:** Never embed raw SQL or DB driver types outside `mmo-storage`. All character saves must respect `OwnershipEpoch` fencing.
- **Non-blocking tick loop:** Persistence and out-of-band services must never block the 30 Hz Bevy `FixedUpdate` loop.

## 5. Toolchain & Verification Commands
- **Target Stack:** Rust stable (`rustc 1.100+`), Bevy `0.20`, `avian3d` `0.8`, `lightyear` `0.31`.
- **Task runner (`justfile`):** OS-aware recipes (`just server`, `just client`, `just two-clients`, `just verify`). On WSL2, `just server` runs Linux `mmo-server` on `0.0.0.0:5000`, `just client` cross-compiles `mmo-client` for `x86_64-pc-windows-msvc` via `cargo-xwin` and runs it natively on Windows, and `just verify`/`test`/`clippy` validate server/sim/protocol on Linux + client on Windows MSVC.
- **Format check:** `cargo fmt --all -- --check` (`just fmt-check`)
- **Lint (zero warnings):** `cargo clippy --workspace --all-targets -- -D warnings` (or `just clippy`)
- **Build workspace:** `cargo check --workspace --all-targets` (or `just check`)
- **Run all tests:** `cargo test --workspace` (or `just test`)
- **Verify headless server build:** `cargo check -p mmo-server` (and `just check-headless` to verify `cargo tree -p mmo-server` excludes `bevy_render` / `bevy_winit` / `bevy_gltf`)
- **Run local PoC (Phase 3+):**
  - Server: `just server` (or `cargo run -p mmo-server`)
  - Client: `just client` (or `cargo run -p mmo-client`, or on WSL2: `cargo xwin build -p mmo-client --target x86_64-pc-windows-msvc`)

## 6. Coding Conventions & Engineering Priorities
- **No hacks or workarounds:** Never solve issues with quick workarounds or hacks. Always choose the most correct, clean solution even if it requires a larger rework.
- **Priorities:** Prioritize **code maintainability** first, with **performance** as a close second.
- Prefer small, focused modules and pure functions for simulation logic so unit tests run fast without networking or graphics.
- Keep `AGENTS.md` strictly **under 150 lines**.
- Do not add new workspace dependencies without noting the rationale in `DECISION_LOG.md` if it introduces an architectural commitment.
- Never silently skip failing tests or suppress clippy warnings without an explicit `// SAFETY:` or `// REASON:` comment.
