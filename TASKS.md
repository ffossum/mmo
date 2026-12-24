# TASKS.md — Active Phase State

## Current Focus
**Active Phase:** Phase 2 — QUIC (`quinn`) Transport & Async-to-Bevy Bridge (see [PLAN.md](./PLAN.md))

## Checklist

### 1. Workspace & Crate Setup (`crates/mmo-net`)
- [ ] Add `quinn 0.11`, `tokio`, `rustls`, `rcgen`, and `crossbeam-channel` to root `Cargo.toml` workspace dependencies and add `crates/mmo-net` to workspace members
- [ ] Create `crates/mmo-net/Cargo.toml` depending on `mmo-protocol` (no Bevy rendering/windowing deps)

### 2. TLS Dev Certificates & Framing (`crates/mmo-net/src/`)
- [ ] Implement dev self-signed TLS certificate generation (`rcgen`) and insecure/pinned dev verifier config in `crates/mmo-net/src/tls.rs` (explicitly marked dev-only)
- [ ] Implement length-prefixed reliable control stream framing (`u32` big-endian length + `MAX_CONTROL_FRAME_BYTES` cap) and MTU-checked datagram send/recv using `mmo_protocol::Codec` in `crates/mmo-net/src/framing.rs`

### 3. QUIC Server & Client Endpoints + Async Bridge
- [ ] Implement `QuicServerEndpoint` and per-session connection tasks bridging inbound/outbound control & datagram messages over bounded channels in `crates/mmo-net/src/server.rs`
- [ ] Implement `QuicClientEndpoint` and client session handle with non-blocking try-recv / send methods for Bevy integration in `crates/mmo-net/src/client.rs`
- [ ] Implement configurable network fault-injection wrapper (artificial latency, jitter, packet drop) in `crates/mmo-net/src/sim_net.rs` for Phase 4 reconciliation tests

### 4. Phase 2 Verification
- [ ] Add localhost QUIC integration tests in `crates/mmo-net/tests/quic_transport.rs` covering:
  - Client ↔ Server handshake (`ClientHello` / `ServerWelcome`) over reliable control stream
  - High-rate `InputBundle` and `WorldSnapshot` exchange over unreliable datagrams
  - Graceful disconnect and abrupt drop cleanup without panics or leaked tasks
- [ ] Run `cargo fmt --all -- --check`
- [ ] Run `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] Run `cargo test --workspace` and verify `cargo tree -p mmo-server` remains headless

## Blockers / Open Questions
- None. Note: macOS `/usr/bin/cc` and `/usr/bin/git` shims require running outside the default sandbox on this machine; keep Cargo fetching separate and run verification cleanly.

## Last Session Summary
- Completed **Phase 1**: scaffolded Rust edition 2024 workspace (`Cargo.toml`, `.gitignore`), implemented `mmo-protocol` (typed IDs, `Codec` trait + `JsonCodec`, JSON v1 control/datagram messages with input sanitization), `mmo-sim` (headless Bevy `0.20` + `avian3d 0.8` 30 Hz `MmoSimPlugin`, deterministic terrain heightfield + static obstacles, kinematic capsule `step_character`), and compiling `mmo-server` / `mmo-client` binaries.
- Verified all Phase 1 Definition of Done checks: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (`4/4` `mmo-protocol` + `5/5` `mmo-sim` tests passed), and `cargo tree -p mmo-server` excludes `bevy_render` and `bevy_winit`.
- Documented `avian3d 0.8` headless feature flags and `Collider::heightfield` column-major `(ix, iz)` grid convention in `DECISION_LOG.md` (ADR-009) so Phase 3 client mesh generation matches physics exactly.
