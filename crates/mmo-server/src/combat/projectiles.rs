use bevy::prelude::*;
use mmo_protocol::{CharacterState, CombatEventKind, ProjectileState};
use mmo_sim::{
    ProjectileStepOutcome, SIM_DT, SpatialQuery, step_projectile_segment, world_static_filter,
};

use super::{CombatSpatialIndex, DamageIntent, OutboundCombatEvent, ServerProjectile};

/// Advances all flying server-authoritative 3D skillshot projectiles with swept collision.
pub(super) fn step_projectiles(
    mut commands: Commands,
    index: Res<CombatSpatialIndex>,
    spatial_query: SpatialQuery,
    mut projectiles: Query<
        (
            Entity,
            &mut ProjectileState,
            &mut ServerProjectile,
            &mut Transform,
        ),
        Without<CharacterState>,
    >,
    mut dmg_writer: MessageWriter<DamageIntent>,
    mut ev_writer: MessageWriter<OutboundCombatEvent>,
) {
    let world_filter = world_static_filter();

    for (proj_entity, mut proj_state, mut srv_proj, mut proj_tf) in &mut projectiles {
        let outcome = step_projectile_segment(
            proj_state.position,
            proj_state.velocity,
            SIM_DT,
            srv_proj.hit_radius,
            srv_proj.owner_id,
            srv_proj.owner_faction,
            &index.hitboxes,
            &spatial_query,
            &world_filter,
        );

        match outcome {
            ProjectileStepOutcome::InFlight(next_pos) => {
                let traveled = proj_state.position.distance(next_pos);
                srv_proj.remaining_distance -= traveled;
                if srv_proj.remaining_distance <= 0.0 {
                    commands.entity(proj_entity).despawn();
                } else {
                    proj_state.position = next_pos;
                    proj_tf.translation = next_pos;
                }
            }
            ProjectileStepOutcome::HitWorld(impact_pos) => {
                ev_writer.write(OutboundCombatEvent(CombatEventKind::ProjectileImpact {
                    ability: srv_proj.ability,
                    position: impact_pos,
                }));
                commands.entity(proj_entity).despawn();
            }
            ProjectileStepOutcome::HitUnit {
                unit_id,
                impact_pos,
            } => {
                ev_writer.write(OutboundCombatEvent(CombatEventKind::ProjectileImpact {
                    ability: srv_proj.ability,
                    position: impact_pos,
                }));
                dmg_writer.write(DamageIntent {
                    attacker: srv_proj.owner_id,
                    target: unit_id,
                    amount: srv_proj.damage,
                    ability: Some(srv_proj.ability),
                });
                commands.entity(proj_entity).despawn();
            }
        }
    }
}
