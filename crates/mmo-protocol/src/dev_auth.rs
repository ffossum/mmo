//! Development-only authentication helpers gated behind the `dev-auth` Cargo feature (ADR-016).
//!
//! Production builds disable `dev-auth` (`--no-default-features`) so no hardcoded signing key can
//! ever be compiled into a release server or client binary.

/// Development-only Netcode private key for local testing and PoC runs.
/// Production deployments must configure keys via environment/secrets and issue per-session signed
/// `ConnectToken`s from an out-of-band Auth service.
pub const DEV_PRIVATE_KEY: [u8; 32] = [
    0x4D, 0x4D, 0x4F, 0x5F, 0x44, 0x45, 0x56, 0x5F, 0x4B, 0x45, 0x59, 0x5F, 0x44, 0x4F, 0x5F, 0x4E,
    0x4F, 0x54, 0x5F, 0x55, 0x53, 0x45, 0x5F, 0x49, 0x4E, 0x5F, 0x50, 0x52, 0x4F, 0x44, 0x21, 0x21,
];
