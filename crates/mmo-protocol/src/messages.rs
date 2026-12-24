use serde::{Deserialize, Serialize};

use crate::ids::{EntityId, SessionId, Tick, ZoneId};

pub const PROTOCOL_VERSION: u32 = 1;
pub const DEFAULT_TICK_RATE_HZ: u16 = 30;
pub const MAX_DATAGRAM_BYTES: usize = 1200;
pub const MAX_CONTROL_FRAME_BYTES: usize = 64 * 1024;

/// Reliable Client -> Server control stream messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ControlClientMsg {
    ClientHello {
        protocol_version: u32,
        codec: String,
        display_name: String,
    },
    ClientGoodbye {
        reason: String,
    },
}

/// Reliable Server -> Client control stream messages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ControlServerMsg {
    ServerWelcome {
        protocol_version: u32,
        session_id: SessionId,
        zone_id: ZoneId,
        player_entity_id: EntityId,
        server_tick: Tick,
        tick_rate_hz: u16,
        world_seed: u64,
    },
    EntitySpawn {
        entity_id: EntityId,
        zone_id: ZoneId,
        archetype: String,
        display_name: String,
        color_rgba: [f32; 4],
        position: [f32; 3],
        yaw: f32,
    },
    EntityDespawn {
        entity_id: EntityId,
        reason: String,
    },
}

/// Single fixed-tick movement intent sampled on the client and simulated on the server.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InputCommand {
    pub seq: u64,
    pub move_forward: f32,
    pub move_right: f32,
    pub yaw: f32,
    pub jump: bool,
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
            seq: self.seq,
            move_forward: forward,
            move_right: right,
            yaw,
            jump: self.jump,
        }
    }
}

/// Unreliable Client -> Server datagrams.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ClientDatagramMsg {
    InputBundle {
        client_tick: Tick,
        commands: Vec<InputCommand>,
    },
}

/// Authoritative per-entity kinematic state transmitted inside `WorldSnapshot`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EntitySnapshot {
    pub entity_id: EntityId,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub yaw: f32,
    pub grounded: bool,
}

/// Unreliable Server -> Client datagrams.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ServerDatagramMsg {
    WorldSnapshot {
        server_tick: Tick,
        zone_id: ZoneId,
        last_processed_input_seq: u64,
        entities: Vec<EntitySnapshot>,
    },
}
