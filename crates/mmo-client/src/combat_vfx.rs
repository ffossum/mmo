use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use mmo_protocol::{
    AbilityId, CHARACTER_HALF_HEIGHT, CombatEventKind, CurrentTarget, EntityId, Faction,
    NetEntityId, Tick, UnitFaction,
};

use crate::characters::CharacterVisual;
use crate::net::{ClientCombatFeed, LocalPlayerEntity};

#[derive(Component)]
struct TargetSelectionRing;

#[derive(Component)]
struct SpellProjectileVfx {
    start: Vec3,
    end: Vec3,
    elapsed: f32,
    duration: f32,
}

#[derive(Component)]
struct ExpandingRingVfx {
    elapsed: f32,
    duration: f32,
    max_scale: f32,
}

#[derive(Resource)]
struct TargetRingMaterials {
    hostile: Handle<StandardMaterial>,
    dummy: Handle<StandardMaterial>,
    friendly: Handle<StandardMaterial>,
}

/// Renders the Classic WoW target selection ground ring and lightweight combat VFX
/// (spell projectiles, Arcane Nova shockwave, melee/heal impact pulses).
pub struct CombatVfxPlugin;

impl Plugin for CombatVfxPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_target_selection_ring)
            .add_systems(
                Update,
                (
                    update_target_selection_ring,
                    spawn_combat_event_vfx,
                    animate_vfx,
                ),
            );
    }
}

fn spawn_target_selection_ring(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let hostile = materials.add(StandardMaterial {
        base_color: Color::srgba(0.95, 0.18, 0.14, 0.92),
        emissive: LinearRgba::new(2.2, 0.25, 0.15, 1.0),
        unlit: true,
        ..default()
    });
    let dummy = materials.add(StandardMaterial {
        base_color: Color::srgba(0.98, 0.78, 0.18, 0.92),
        emissive: LinearRgba::new(2.0, 1.4, 0.2, 1.0),
        unlit: true,
        ..default()
    });
    let friendly = materials.add(StandardMaterial {
        base_color: Color::srgba(0.22, 0.92, 0.42, 0.92),
        emissive: LinearRgba::new(0.25, 2.0, 0.45, 1.0),
        unlit: true,
        ..default()
    });

    let ring_mesh = meshes.add(Torus::new(0.055, 0.74));
    commands.spawn((
        Name::new("TargetSelectionRing"),
        TargetSelectionRing,
        Mesh3d(ring_mesh),
        MeshMaterial3d(hostile.clone()),
        Transform::default(),
        Visibility::Hidden,
    ));

    commands.insert_resource(TargetRingMaterials {
        hostile,
        dummy,
        friendly,
    });
}

#[allow(clippy::type_complexity)]
fn update_target_selection_ring(
    local_player: Res<LocalPlayerEntity>,
    ring_mats: Res<TargetRingMaterials>,
    local_targets: Query<&CurrentTarget>,
    units: Query<(&NetEntityId, Option<&UnitFaction>)>,
    visuals: Query<(&CharacterVisual, &Transform), Without<TargetSelectionRing>>,
    mut ring_query: Query<
        (
            &mut Transform,
            &mut Visibility,
            &mut MeshMaterial3d<StandardMaterial>,
        ),
        With<TargetSelectionRing>,
    >,
) {
    let Ok((mut ring_tf, mut ring_vis, mut ring_mat)) = ring_query.single_mut() else {
        return;
    };

    let target_id = local_player
        .0
        .and_then(|e| local_targets.get(e).ok())
        .and_then(|t| t.0);

    let Some(target_id) = target_id else {
        *ring_vis = Visibility::Hidden;
        return;
    };

    for (visual, visual_tf) in &visuals {
        if let Ok((net_id, faction)) = units.get(visual.sim_entity)
            && net_id.0 == target_id
        {
            ring_tf.translation = Vec3::new(
                visual_tf.translation.x,
                visual_tf.translation.y - CHARACTER_HALF_HEIGHT + 0.08,
                visual_tf.translation.z,
            );
            ring_tf.rotation = Quat::IDENTITY;
            ring_mat.0 = match faction.map(|f| f.0) {
                Some(Faction::HostileNpc) => ring_mats.hostile.clone(),
                Some(Faction::TrainingDummy) => ring_mats.dummy.clone(),
                _ => ring_mats.friendly.clone(),
            };
            *ring_vis = Visibility::Visible;
            return;
        }
    }

    *ring_vis = Visibility::Hidden;
}

fn spawn_combat_event_vfx(
    mut commands: Commands,
    feed: Res<ClientCombatFeed>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    units: Query<&NetEntityId>,
    visuals: Query<(&CharacterVisual, &Transform)>,
) {
    if feed.frame_events.is_empty() {
        return;
    }

    let mut pos_by_id: HashMap<EntityId, Vec3> = HashMap::new();
    for (visual, tf) in &visuals {
        if let Ok(net_id) = units.get(visual.sim_entity) {
            pos_by_id.insert(net_id.0, tf.translation);
        }
    }

    let mut spawned_novas: HashSet<(EntityId, Tick)> = HashSet::new();

    for ev in &feed.frame_events {
        match ev.kind {
            CombatEventKind::AbilityHit {
                caster,
                target,
                ability,
                is_heal,
                ..
            } => {
                let caster_pos = pos_by_id.get(&caster).copied();
                let target_pos = pos_by_id.get(&target).copied();

                match ability {
                    AbilityId::Fireball | AbilityId::Smite => {
                        if let (Some(start), Some(end)) = (caster_pos, target_pos) {
                            let color = if ability == AbilityId::Fireball {
                                LinearRgba::new(4.0, 1.4, 0.2, 1.0)
                            } else {
                                LinearRgba::new(0.8, 2.6, 4.0, 1.0)
                            };
                            let base = if ability == AbilityId::Fireball {
                                Color::srgb(1.0, 0.55, 0.12)
                            } else {
                                Color::srgb(0.45, 0.88, 1.0)
                            };
                            let mesh = meshes.add(Sphere::new(0.24));
                            let mat = materials.add(StandardMaterial {
                                base_color: base,
                                emissive: color,
                                unlit: true,
                                ..default()
                            });
                            commands.spawn((
                                SpellProjectileVfx {
                                    start: start + Vec3::Y * 0.3,
                                    end: end + Vec3::Y * 0.25,
                                    elapsed: 0.0,
                                    duration: 0.22,
                                },
                                Mesh3d(mesh),
                                MeshMaterial3d(mat),
                                Transform::from_translation(start + Vec3::Y * 0.3),
                            ));
                        }
                    }
                    AbilityId::ArcaneNova => {
                        if let Some(pos) = caster_pos
                            && spawned_novas.insert((caster, ev.tick))
                        {
                            let mesh = meshes.add(Torus::new(0.08, 1.0));
                            let mat = materials.add(StandardMaterial {
                                base_color: Color::srgba(0.68, 0.35, 1.0, 0.9),
                                emissive: LinearRgba::new(1.8, 0.6, 3.6, 1.0),
                                unlit: true,
                                ..default()
                            });
                            commands.spawn((
                                ExpandingRingVfx {
                                    elapsed: 0.0,
                                    duration: 0.36,
                                    max_scale: AbilityId::ArcaneNova.spec().aoe_radius,
                                },
                                Mesh3d(mesh),
                                MeshMaterial3d(mat),
                                Transform::from_translation(Vec3::new(
                                    pos.x,
                                    pos.y - CHARACTER_HALF_HEIGHT + 0.15,
                                    pos.z,
                                ))
                                .with_scale(Vec3::splat(0.4)),
                            ));
                        }
                    }
                    AbilityId::LesserHeal if is_heal => {
                        if let Some(pos) = target_pos {
                            let mesh = meshes.add(Torus::new(0.06, 0.7));
                            let mat = materials.add(StandardMaterial {
                                base_color: Color::srgba(0.25, 0.95, 0.45, 0.9),
                                emissive: LinearRgba::new(0.4, 2.8, 0.8, 1.0),
                                unlit: true,
                                ..default()
                            });
                            commands.spawn((
                                ExpandingRingVfx {
                                    elapsed: 0.0,
                                    duration: 0.40,
                                    max_scale: 1.8,
                                },
                                Mesh3d(mesh),
                                MeshMaterial3d(mat),
                                Transform::from_translation(Vec3::new(
                                    pos.x,
                                    pos.y - CHARACTER_HALF_HEIGHT + 0.25,
                                    pos.z,
                                )),
                            ));
                        }
                    }
                    AbilityId::Strike => {
                        if let Some(pos) = target_pos {
                            let mesh = meshes.add(Torus::new(0.06, 0.55));
                            let mat = materials.add(StandardMaterial {
                                base_color: Color::srgba(1.0, 0.78, 0.25, 0.9),
                                emissive: LinearRgba::new(3.0, 1.8, 0.3, 1.0),
                                unlit: true,
                                ..default()
                            });
                            commands.spawn((
                                ExpandingRingVfx {
                                    elapsed: 0.0,
                                    duration: 0.22,
                                    max_scale: 1.6,
                                },
                                Mesh3d(mesh),
                                MeshMaterial3d(mat),
                                Transform::from_translation(pos + Vec3::Y * 0.2),
                            ));
                        }
                    }
                    _ => {}
                }
            }
            CombatEventKind::AutoAttackHit { target, .. } => {
                if let Some(pos) = pos_by_id.get(&target).copied() {
                    let mesh = meshes.add(Torus::new(0.05, 0.42));
                    let mat = materials.add(StandardMaterial {
                        base_color: Color::srgba(1.0, 0.32, 0.22, 0.85),
                        emissive: LinearRgba::new(2.5, 0.5, 0.3, 1.0),
                        unlit: true,
                        ..default()
                    });
                    commands.spawn((
                        ExpandingRingVfx {
                            elapsed: 0.0,
                            duration: 0.18,
                            max_scale: 1.35,
                        },
                        Mesh3d(mesh),
                        MeshMaterial3d(mat),
                        Transform::from_translation(pos + Vec3::Y * 0.15),
                    ));
                }
            }
            CombatEventKind::CastInterrupted { .. }
            | CombatEventKind::UnitDied { .. }
            | CombatEventKind::UnitRespawned { .. } => {}
        }
    }
}

fn animate_vfx(
    mut commands: Commands,
    time: Res<Time>,
    mut projectiles: Query<(Entity, &mut SpellProjectileVfx, &mut Transform)>,
    mut rings: Query<(Entity, &mut ExpandingRingVfx, &mut Transform), Without<SpellProjectileVfx>>,
) {
    let dt = time.delta_secs();

    for (entity, mut proj, mut tf) in &mut projectiles {
        proj.elapsed += dt;
        let t = (proj.elapsed / proj.duration).clamp(0.0, 1.0);
        // Slight upward arc for a satisfying classic spell trajectory.
        let arc_y = (t * std::f32::consts::PI).sin() * 0.45;
        tf.translation = proj.start.lerp(proj.end, t) + Vec3::Y * arc_y;
        if proj.elapsed >= proj.duration {
            commands.entity(entity).despawn();
        }
    }

    for (entity, mut ring, mut tf) in &mut rings {
        ring.elapsed += dt;
        let t = (ring.elapsed / ring.duration).clamp(0.0, 1.0);
        let scale = 0.4 + (ring.max_scale - 0.4) * t;
        tf.scale = Vec3::new(scale, 1.0, scale);
        if ring.elapsed >= ring.duration {
            commands.entity(entity).despawn();
        }
    }
}
