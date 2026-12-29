use std::time::Duration;

use bevy::ecs::entity::{EntityMapper, MapEntities};
use bevy::prelude::Reflect;
use serde::{Deserialize, Serialize};

use crate::ids::{CharacterId, EntityId, OwnershipEpoch, SessionId, ZoneId};

pub const PROTOCOL_VERSION: u32 = 1;
pub const PROTOCOL_ID: u64 = 0x4D4D_4F5F_5631_0001;
pub const DEFAULT_TICK_RATE_HZ: u16 = 30;
pub const DEFAULT_SERVER_PORT: u16 = 5000;
/// Generous Netcode idle timeout (seconds) so debug builds & initial shader compilation never spuriously disconnect.
pub const NETCODE_CLIENT_TIMEOUT_SECS: i32 = 15;
pub const NETCODE_TOKEN_EXPIRE_SECS: i32 = 60;

/// Parses a 64-character hex string (e.g. from `MMO_NETCODE_KEY_HEX`) into a 32-byte Netcode key.
pub fn parse_netcode_key_hex(hex: &str) -> Result<[u8; 32], &'static str> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return Err("Netcode key hex must be exactly 64 hexadecimal characters (32 bytes)");
    }
    let bytes = trimmed.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = decode_hex_nibble(bytes[i * 2])?;
        let lo = decode_hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn decode_hex_nibble(b: u8) -> Result<u8, &'static str> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err("Netcode key hex contains non-hexadecimal characters"),
    }
}

/// Exact shared fixed-tick duration used by `mmo-sim` and `lightyear` (`30 Hz`).
#[must_use]
pub fn sim_tick_duration() -> Duration {
    Duration::from_secs_f64(1.0 / f64::from(DEFAULT_TICK_RATE_HZ))
}

/// Reliable ordered channel for handshake, welcome metadata, and future zone handoff messages.
pub struct ControlChannel;

/// Reliable Client -> Server greeting sent immediately upon connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct ClientHello {
    pub protocol_version: u32,
    pub display_name: String,
}

/// Reliable Server -> Client session welcome carrying initial zone, identity & terrain metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub struct ServerWelcome {
    pub protocol_version: u32,
    pub session_id: SessionId,
    pub character_id: CharacterId,
    pub ownership_epoch: OwnershipEpoch,
    pub zone_id: ZoneId,
    pub player_entity_id: EntityId,
    pub tick_rate_hz: u16,
    pub world_seed: u64,
}

/// Single fixed-tick movement intent sampled on the client and simulated on the server.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
pub struct InputCommand {
    pub move_forward: f32,
    pub move_right: f32,
    pub yaw: f32,
    pub jump: bool,
}

impl MapEntities for InputCommand {
    fn map_entities<M: EntityMapper>(&mut self, _entity_mapper: &mut M) {}
}

impl InputCommand {
    /// Returns a server-safe input with finite floats and horizontal movement clamped to unit length.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let mut forward = if self.move_forward.is_finite() {
            self.move_forward
        } else {
            0.0
        };
        let mut right = if self.move_right.is_finite() {
            self.move_right
        } else {
            0.0
        };

        let len_sq = forward * forward + right * right;
        if len_sq > 1.0 {
            let len = len_sq.sqrt();
            forward /= len;
            right /= len;
        }

        let yaw = if self.yaw.is_finite() {
            self.yaw.rem_euclid(std::f32::consts::TAU)
        } else {
            0.0
        };

        Self {
            move_forward: forward,
            move_right: right,
            yaw,
            jump: self.jump,
        }
    }
}
