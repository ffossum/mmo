pub mod combat;
pub mod components;
#[cfg(feature = "dev-auth")]
pub mod dev_auth;
pub mod ids;
pub mod messages;

use bevy::prelude::*;
use lightyear::prelude::*;

pub use combat::{
    ABILITY_COUNT, AbilityDelivery, AbilityId, AbilitySpec, ActionError, ActionErrorKind,
    ActiveCast, ActiveTelegraph, AimData, COMBAT_DROP_TICKS, CancelCastRequest, CastState,
    CombatChannel, CombatCooldowns, CombatEvent, CombatEventKind, CombatVitals, EnemyTelegraph,
    Faction, GCD_TICKS, INPUT_BUFFER_TICKS, MELEE_CLEAVE_HALF_ANGLE_RAD, NPC_RESPAWN_TICKS,
    PLAYER_RESPAWN_TICKS, ProjectileState, TelegraphShape, UnitFaction, UpdateCastAimRequest,
    UseAbilityRequest, lerp_projectile_state,
};

pub use components::{
    CHARACTER_CYLINDER_LENGTH, CHARACTER_HALF_HEIGHT, CHARACTER_RADIUS, CharacterState,
    NetEntityId, PlayerAppearance, ROLLBACK_POSITION_EPSILON, ROLLBACK_VELOCITY_EPSILON,
    SKIN_WIDTH, lerp_angle, lerp_character_state, should_rollback_character_state,
};
pub use ids::{CharacterId, EntityId, OwnershipEpoch, SessionId, Tick, TransportId, ZoneId};
pub use messages::{
    ClientHello, ControlChannel, DEFAULT_SERVER_PORT, DEFAULT_TICK_RATE_HZ, InputCommand,
    NETCODE_CLIENT_TIMEOUT_SECS, NETCODE_TOKEN_EXPIRE_SECS, PROTOCOL_ID, PROTOCOL_VERSION,
    ServerWelcome, parse_netcode_key_hex, sim_tick_duration,
};

/// Shared `lightyear` protocol plugin registered identically on `mmo-server` and `mmo-client`
/// immediately after `ServerPlugins` / `ClientPlugins`.
#[derive(Debug, Default, Clone, Copy)]
pub struct MmoProtocolPlugin;

impl Plugin for MmoProtocolPlugin {
    fn build(&self, app: &mut App) {
        // Reliable ordered control channel for handshake and session metadata.
        app.add_channel::<ControlChannel>(ChannelSettings {
            mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
            ..default()
        })
        .add_direction(NetworkDirection::Bidirectional);

        // Reliable ordered combat channel for targeting, abilities, errors, and combat events.
        app.add_channel::<CombatChannel>(ChannelSettings {
            mode: ChannelMode::OrderedReliable(ReliableSettings::default()),
            ..default()
        })
        .add_direction(NetworkDirection::Bidirectional);

        app.register_message::<ClientHello>()
            .add_direction(NetworkDirection::ClientToServer);
        app.register_message::<ServerWelcome>()
            .add_direction(NetworkDirection::ServerToClient);

        app.register_message::<UseAbilityRequest>()
            .add_direction(NetworkDirection::ClientToServer);
        app.register_message::<UpdateCastAimRequest>()
            .add_direction(NetworkDirection::ClientToServer);
        app.register_message::<CancelCastRequest>()
            .add_direction(NetworkDirection::ClientToServer);
        app.register_message::<ActionError>()
            .add_direction(NetworkDirection::ServerToClient);
        app.register_message::<CombatEvent>()
            .add_direction(NetworkDirection::ServerToClient);

        // Native client-to-server fixed-tick input streaming + rollback history.
        app.add_plugins(lightyear::prelude::input::native::InputPlugin::<InputCommand>::default());

        // Replicated components.
        app.component::<NetEntityId>().replicate();
        app.component::<PlayerAppearance>().replicate();
        app.component::<UnitFaction>().replicate();
        app.component::<CombatVitals>().replicate();
        app.component::<CastState>().replicate();
        app.component::<EnemyTelegraph>().replicate();
        app.component::<CombatCooldowns>().replicate();
        app.component::<ProjectileState>().replicate();
        app.interpolate_with::<ProjectileState>(InterpolationFns::interpolate(
            lerp_projectile_state,
        ));
        app.component::<CharacterState>()
            .replicate()
            .predict()
            .with_rollback_condition(should_rollback_character_state);
        app.interpolate_with::<CharacterState>(InterpolationFns::interpolate(lerp_character_state));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_command_sanitizes_nans_and_normalizes_diagonals() {
        let diag = InputCommand {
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

    #[test]
    fn lerp_character_state_interpolates_position_and_wraps_yaw_shortest_arc() {
        let a = CharacterState {
            position: Vec3::new(0.0, 1.0, 0.0),
            velocity: Vec3::ZERO,
            yaw: std::f32::consts::TAU - 0.1,
            grounded: true,
            ..Default::default()
        };
        let b = CharacterState {
            position: Vec3::new(10.0, 3.0, -4.0),
            velocity: Vec3::new(2.0, 0.0, 0.0),
            yaw: 0.1,
            grounded: false,
            ..Default::default()
        };

        let mid = lerp_character_state(a, b, 0.5);
        assert!((mid.position - Vec3::new(5.0, 2.0, -2.0)).length() < 1e-5);
        assert!((mid.velocity - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-5);
        // Shortest arc across 0/TAU should land right near 0 (not PI!).
        let dist_to_zero = mid.yaw.min(std::f32::consts::TAU - mid.yaw);
        assert!(dist_to_zero < 1e-4, "expected yaw near 0, got {}", mid.yaw);
    }

    #[test]
    fn rollback_predicate_respects_position_and_grounded_tolerance() {
        let base = CharacterState::standing_at(0.0, 0.0, 0.0, 0.0);
        let tiny_drift = CharacterState {
            position: base.position + Vec3::new(0.005, 0.0, 0.0),
            ..base
        };
        assert!(!should_rollback_character_state(&base, &tiny_drift));

        let large_drift = CharacterState {
            position: base.position + Vec3::new(0.1, 0.0, 0.0),
            ..base
        };
        assert!(should_rollback_character_state(&base, &large_drift));

        let airborne = CharacterState {
            grounded: false,
            ..base
        };
        assert!(should_rollback_character_state(&base, &airborne));
    }

    #[test]
    fn transport_relative_lerp_and_rollback_handle_same_and_cross_transport() {
        let tid = TransportId::new(2);
        let a = CharacterState {
            position: Vec3::new(10.0, 2.0, 20.0),
            velocity: Vec3::ZERO,
            yaw: 0.2,
            grounded: true,
            standing_on: Some(tid),
            transport_local_pos: Vec3::new(-1.0, 0.92, 0.0),
            transport_local_yaw: std::f32::consts::TAU - 0.1,
        };
        let b = CharacterState {
            position: Vec3::new(14.0, 2.0, 20.0),
            velocity: Vec3::ZERO,
            yaw: 0.4,
            grounded: true,
            standing_on: Some(tid),
            transport_local_pos: Vec3::new(1.0, 0.92, 2.0),
            transport_local_yaw: 0.1,
        };

        // Same transport: preserves standing_on and interpolates local coordinates cleanly.
        let mid = lerp_character_state(a, b, 0.5);
        assert_eq!(mid.standing_on, Some(tid));
        assert!((mid.transport_local_pos - Vec3::new(0.0, 0.92, 1.0)).length() < 1e-5);
        let local_yaw_err = mid
            .transport_local_yaw
            .min(std::f32::consts::TAU - mid.transport_local_yaw);
        assert!(local_yaw_err < 1e-4);

        // Cross-boundary boarding/disembarking: falls back to world coords with standing_on = None.
        let off_deck = CharacterState::standing_at(14.0, 1.1, 20.0, 0.4);
        let crossing = lerp_character_state(a, off_deck, 0.5);
        assert_eq!(crossing.standing_on, None);
        assert_eq!(crossing.transport_local_pos, Vec3::ZERO);

        // Rollback on same transport uses local epsilon (ignores large world drift if local matches).
        let same_local_diff_world = CharacterState {
            position: a.position + Vec3::new(5.0, 0.0, 0.0),
            transport_local_pos: a.transport_local_pos + Vec3::new(0.005, 0.0, 0.0),
            ..a
        };
        assert!(!should_rollback_character_state(&a, &same_local_diff_world));

        let large_local_drift = CharacterState {
            transport_local_pos: a.transport_local_pos + Vec3::new(0.1, 0.0, 0.0),
            ..a
        };
        assert!(should_rollback_character_state(&a, &large_local_drift));

        // Transport mismatch always triggers rollback even if world position matches.
        let diff_transport = CharacterState {
            standing_on: None,
            ..a
        };
        assert!(should_rollback_character_state(&a, &diff_transport));
    }

    #[test]
    fn parse_netcode_key_hex_validates_length_and_hex_digits() {
        let valid = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
        let key = parse_netcode_key_hex(valid).expect("valid 64-char hex key");
        assert_eq!(key[0], 0x00);
        assert_eq!(key[15], 0x0f);
        assert_eq!(key[31], 0x1f);

        assert!(parse_netcode_key_hex("deadbeef").is_err());
        assert!(
            parse_netcode_key_hex(
                "zz0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
            )
            .is_err()
        );
    }
}
