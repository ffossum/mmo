pub mod codec;
pub mod ids;
pub mod messages;

pub use codec::{Codec, CodecError, JsonCodec};
pub use ids::{CharacterId, EntityId, OwnershipEpoch, SessionId, Tick, ZoneId};
pub use messages::{
    ClientDatagramMsg, ControlClientMsg, ControlServerMsg, DEFAULT_TICK_RATE_HZ, EntitySnapshot,
    InputCommand, MAX_CONTROL_FRAME_BYTES, MAX_DATAGRAM_BYTES, PROTOCOL_VERSION, ServerDatagramMsg,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_codec_round_trips_control_client_messages() {
        let codec = JsonCodec;
        let messages = [
            ControlClientMsg::ClientHello {
                protocol_version: PROTOCOL_VERSION,
                codec: JsonCodec::FORMAT_ID.to_string(),
                display_name: "Arthas".to_string(),
            },
            ControlClientMsg::ClientGoodbye {
                reason: "user_quit".to_string(),
            },
        ];

        for msg in messages {
            let bytes = codec.encode(&msg).expect("encode ControlClientMsg");
            let json_text = std::str::from_utf8(&bytes).expect("valid utf8 json");
            assert!(json_text.contains("\"type\""));
            let decoded: ControlClientMsg = codec.decode(&bytes).expect("decode ControlClientMsg");
            assert_eq!(decoded, msg);
        }
    }

    #[test]
    fn json_codec_round_trips_control_server_messages() {
        let codec = JsonCodec;
        let messages = [
            ControlServerMsg::ServerWelcome {
                protocol_version: PROTOCOL_VERSION,
                session_id: SessionId(42),
                zone_id: ZoneId(1),
                player_entity_id: EntityId(1001),
                server_tick: Tick(8420),
                tick_rate_hz: DEFAULT_TICK_RATE_HZ,
                world_seed: 1337,
            },
            ControlServerMsg::EntitySpawn {
                entity_id: EntityId(1002),
                zone_id: ZoneId(1),
                archetype: "player_capsule".to_string(),
                display_name: "Jaina".to_string(),
                color_rgba: [0.2, 0.5, 0.9, 1.0],
                position: [12.5, 1.0, -4.0],
                yaw: 1.57,
            },
            ControlServerMsg::EntityDespawn {
                entity_id: EntityId(1002),
                reason: "left_aoi".to_string(),
            },
        ];

        for msg in messages {
            let bytes = codec.encode(&msg).expect("encode ControlServerMsg");
            let decoded: ControlServerMsg = codec.decode(&bytes).expect("decode ControlServerMsg");
            assert_eq!(decoded, msg);
        }
    }

    #[test]
    fn json_codec_round_trips_datagram_messages() {
        let codec = JsonCodec;

        let input_bundle = ClientDatagramMsg::InputBundle {
            client_tick: Tick(910),
            commands: vec![
                InputCommand {
                    seq: 909,
                    move_forward: 1.0,
                    move_right: 0.0,
                    yaw: 0.785,
                    jump: false,
                },
                InputCommand {
                    seq: 910,
                    move_forward: 1.0,
                    move_right: 0.0,
                    yaw: 0.802,
                    jump: true,
                },
            ],
        };
        let bytes = codec.encode(&input_bundle).expect("encode InputBundle");
        let decoded: ClientDatagramMsg = codec.decode(&bytes).expect("decode InputBundle");
        assert_eq!(decoded, input_bundle);

        let snapshot = ServerDatagramMsg::WorldSnapshot {
            server_tick: Tick(8451),
            zone_id: ZoneId(1),
            last_processed_input_seq: 909,
            entities: vec![
                EntitySnapshot {
                    entity_id: EntityId(1001),
                    position: [10.42, 1.05, -2.18],
                    velocity: [4.95, 0.0, 0.12],
                    yaw: 0.785,
                    grounded: true,
                },
                EntitySnapshot {
                    entity_id: EntityId(1002),
                    position: [12.5, 1.0, -4.0],
                    velocity: [0.0, 0.0, 0.0],
                    yaw: 1.57,
                    grounded: true,
                },
            ],
        };
        let bytes = codec.encode(&snapshot).expect("encode WorldSnapshot");
        assert!(
            bytes.len() <= MAX_DATAGRAM_BYTES,
            "2-entity JSON snapshot should stay well under MTU budget"
        );
        let decoded: ServerDatagramMsg = codec.decode(&bytes).expect("decode WorldSnapshot");
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn input_command_sanitizes_nans_and_normalizes_diagonals() {
        let diag = InputCommand {
            seq: 1,
            move_forward: 2.0,
            move_right: 2.0,
            yaw: -std::f32::consts::FRAC_PI_2,
            jump: true,
        }
        .sanitized();
        let mag = (diag.move_forward.powi(2) + diag.move_right.powi(2)).sqrt();
        assert!((mag - 1.0).abs() < 1e-5);
        assert!(diag.yaw >= 0.0 && diag.yaw < std::f32::consts::TAU);

        let bad = InputCommand {
            seq: 2,
            move_forward: f32::NAN,
            move_right: f32::INFINITY,
            yaw: f32::NEG_INFINITY,
            jump: false,
        }
        .sanitized();
        assert_eq!(bad.move_forward, 0.0);
        assert_eq!(bad.move_right, 0.0);
        assert_eq!(bad.yaw, 0.0);
    }
}
