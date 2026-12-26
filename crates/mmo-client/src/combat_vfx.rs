use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use lightyear::prelude::Interpolated;
use mmo_protocol::{
    AbilityId, CHARACTER_HALF_HEIGHT, CastState, CombatEventKind, EnemyTelegraph, ProjectileState,
    TelegraphShape,
};
use mmo_sim::forward_from_yaw;

use crate::camera::OrbitCamera;
use crate::net::{ClientCombatFeed, LocalPlayerEntity};
use crate::targeting::CrosshairAimState;

#[derive(Component)]
struct GroundAimPreviewRing;

#[derive(Component)]
struct HasProjectileVisual;

#[derive(Component)]
struct ProjectileVisual {
    sim_entity: Entity,
}

#[derive(Component)]
struct EnemyTelegraphVisual {
    owner_sim_entity: Entity,
    outer_entity: Entity,
    fill_entity: Entity,
    is_cone: bool,
}

#[derive(Component)]
struct ExpandingRingVfx {
    elapsed: f32,
    duration: f32,
    start_scale: f32,
    max_scale: f32,
}

#[derive(Component)]
struct CleaveArcVfx {
    elapsed: f32,
    duration: f32,
}

#[derive(Resource)]
struct GroundAimMaterials {
    neutral: Handle<StandardMaterial>,
    heal_cast: Handle<StandardMaterial>,
}

#[derive(Resource)]
struct TelegraphAssets {
    circle_outer_mesh: Handle<Mesh>,
    circle_fill_mesh: Handle<Mesh>,
    cone_mesh: Handle<Mesh>,
    outer_mat: Handle<StandardMaterial>,
    fill_mat: Handle<StandardMaterial>,
}

/// Renders live ground-aim ring previews, replicated 3D skillshot projectile orbs,
/// filling red enemy attack telegraphs (cones & circles), melee cleave sweeps, ground AoE bursts,
/// and projectile impacts.
pub struct CombatVfxPlugin;

impl Plugin for CombatVfxPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, (spawn_ground_aim_preview, setup_telegraph_assets))
            .add_systems(
                Update,
                (
                    update_ground_aim_preview,
                    sync_enemy_telegraph_visuals,
                    spawn_projectile_visuals,
                    update_projectile_visuals,
                    spawn_combat_event_vfx,
                    animate_vfx,
                ),
            );
    }
}

/// Builds a flat upward-facing unit-radius (`r = 1.0`) sector fan centered at origin extending
/// along `-Z` with half-angle `half_angle_rad` (for crisp ground cone telegraphs).
fn build_cone_sector_mesh(half_angle_rad: f32, segments: usize) -> Mesh {
    let mut positions = Vec::with_capacity(segments + 2);
    let mut normals = Vec::with_capacity(segments + 2);
    let mut uvs = Vec::with_capacity(segments + 2);
    let mut indices = Vec::with_capacity(segments * 3);

    positions.push([0.0, 0.0, 0.0]);
    normals.push([0.0, 1.0, 0.0]);
    uvs.push([0.5, 0.5]);

    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        let angle = -half_angle_rad + t * (2.0 * half_angle_rad);
        let x = angle.sin();
        let z = -angle.cos();
        positions.push([x, 0.0, z]);
        normals.push([0.0, 1.0, 0.0]);
        uvs.push([0.5 + x * 0.5, 0.5 + z * 0.5]);
    }

    for i in 0..segments {
        // Counter-clockwise winding viewed from +Y so top face is front-facing.
        indices.push(0_u32);
        indices.push((i + 2) as u32);
        indices.push((i + 1) as u32);
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn setup_telegraph_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let circle_outer_mesh = meshes.add(Cylinder::new(1.0, 0.02));
    let circle_fill_mesh = meshes.add(Cylinder::new(1.0, 0.025));
    let cone_mesh = meshes.add(build_cone_sector_mesh(50.0_f32.to_radians(), 18));

    let outer_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.85, 0.12, 0.10, 0.24),
        emissive: LinearRgba::new(0.8, 0.06, 0.05, 1.0),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        cull_mode: None,
        ..default()
    });
    let fill_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(1.0, 0.18, 0.12, 0.56),
        emissive: LinearRgba::new(2.2, 0.18, 0.10, 1.0),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        cull_mode: None,
        ..default()
    });

    commands.insert_resource(TelegraphAssets {
        circle_outer_mesh,
        circle_fill_mesh,
        cone_mesh,
        outer_mat,
        fill_mat,
    });
}

fn spawn_ground_aim_preview(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let neutral = materials.add(StandardMaterial {
        base_color: Color::srgba(0.75, 0.90, 1.0, 0.55),
        emissive: LinearRgba::new(0.4, 0.9, 1.4, 1.0),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    });
    let heal_cast = materials.add(StandardMaterial {
        base_color: Color::srgba(0.25, 0.96, 0.48, 0.78),
        emissive: LinearRgba::new(0.4, 2.4, 0.8, 1.0),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    });

    let ring_mesh = meshes.add(Torus::new(0.045, 1.0));
    commands.spawn((
        Name::new("GroundAimPreviewRing"),
        GroundAimPreviewRing,
        Mesh3d(ring_mesh),
        MeshMaterial3d(neutral.clone()),
        Transform::default(),
        Visibility::Hidden,
    ));

    commands.insert_resource(GroundAimMaterials { neutral, heal_cast });
}

#[allow(clippy::type_complexity)]
fn update_ground_aim_preview(
    aim_state: Res<CrosshairAimState>,
    mats: Res<GroundAimMaterials>,
    local_player: Res<LocalPlayerEntity>,
    local_casts: Query<&CastState>,
    cameras: Query<&OrbitCamera>,
    mut ring_query: Query<
        (
            &mut Transform,
            &mut Visibility,
            &mut MeshMaterial3d<StandardMaterial>,
        ),
        With<GroundAimPreviewRing>,
    >,
) {
    let Ok((mut tf, mut vis, mut mat)) = ring_query.single_mut() else {
        return;
    };
    let orbiting = cameras.single().is_ok_and(|c| c.rmb_orbiting);
    if !aim_state.has_cursor_aim || orbiting {
        *vis = Visibility::Hidden;
        return;
    }

    let casting_heal = local_player
        .0
        .and_then(|e| local_casts.get(e).ok())
        .and_then(|c| c.0)
        .is_some_and(|active| active.ability == AbilityId::LesserHeal);

    let radius = if casting_heal {
        mat.0 = mats.heal_cast.clone();
        AbilityId::LesserHeal.spec().radius
    } else {
        mat.0 = mats.neutral.clone();
        0.55
    };

    tf.translation = aim_state.clamped_ground_point + Vec3::Y * 0.08;
    tf.scale = Vec3::new(radius, 1.0, radius);
    *vis = Visibility::Visible;
}

/// Synchronizes ground-hugging red wind-up telegraphs with replicated `EnemyTelegraph` components.
fn sync_enemy_telegraph_visuals(
    mut commands: Commands,
    assets: Res<TelegraphAssets>,
    telegraphs: Query<(Entity, &EnemyTelegraph)>,
    existing: Query<(Entity, &EnemyTelegraphVisual)>,
    mut transforms: Query<&mut Transform>,
) {
    let mut visual_by_owner: HashMap<Entity, (Entity, Entity, Entity, bool)> = HashMap::new();
    for (tracker_entity, vis) in &existing {
        visual_by_owner.insert(
            vis.owner_sim_entity,
            (
                tracker_entity,
                vis.outer_entity,
                vis.fill_entity,
                vis.is_cone,
            ),
        );
    }

    let mut active_owners = HashMap::new();
    for (sim_entity, tel) in &telegraphs {
        if let Some(active) = tel.0 {
            active_owners.insert(sim_entity, active);
        }
    }

    // Despawn finished/cleared telegraphs.
    for (owner, (tracker, outer, fill, _)) in &visual_by_owner {
        if !active_owners.contains_key(owner) {
            commands.entity(*outer).despawn();
            commands.entity(*fill).despawn();
            commands.entity(*tracker).despawn();
        }
    }

    // Spawn or update active filling telegraphs.
    for (owner, active) in active_owners {
        let (is_cone, target_scale) = match active.shape {
            TelegraphShape::Cone { range, .. } => (true, range),
            TelegraphShape::Circle { radius } => (false, radius),
        };
        let fill_scale = (target_scale * active.progress()).max(0.08);
        let ground_pos = Vec3::new(
            active.origin.x,
            active.origin.y - CHARACTER_HALF_HEIGHT + 0.07,
            active.origin.z,
        );
        let rot = if is_cone {
            Quat::from_rotation_y(active.yaw)
        } else {
            Quat::IDENTITY
        };

        if let Some(&(_, outer, fill, prev_is_cone)) = visual_by_owner.get(&owner)
            && prev_is_cone == is_cone
        {
            if let Ok(mut tf) = transforms.get_mut(outer) {
                tf.translation = ground_pos;
                tf.rotation = rot;
                tf.scale = Vec3::new(target_scale, 1.0, target_scale);
            }
            if let Ok(mut tf) = transforms.get_mut(fill) {
                tf.translation = ground_pos + Vec3::Y * 0.015;
                tf.rotation = rot;
                tf.scale = Vec3::new(fill_scale, 1.0, fill_scale);
            }
        } else {
            let (outer_mesh, fill_mesh) = if is_cone {
                (assets.cone_mesh.clone(), assets.cone_mesh.clone())
            } else {
                (
                    assets.circle_outer_mesh.clone(),
                    assets.circle_fill_mesh.clone(),
                )
            };
            let outer_entity = commands
                .spawn((
                    Mesh3d(outer_mesh),
                    MeshMaterial3d(assets.outer_mat.clone()),
                    Transform::from_translation(ground_pos)
                        .with_rotation(rot)
                        .with_scale(Vec3::new(target_scale, 1.0, target_scale)),
                ))
                .id();
            let fill_entity = commands
                .spawn((
                    Mesh3d(fill_mesh),
                    MeshMaterial3d(assets.fill_mat.clone()),
                    Transform::from_translation(ground_pos + Vec3::Y * 0.015)
                        .with_rotation(rot)
                        .with_scale(Vec3::new(fill_scale, 1.0, fill_scale)),
                ))
                .id();
            commands.spawn(EnemyTelegraphVisual {
                owner_sim_entity: owner,
                outer_entity,
                fill_entity,
                is_cone,
            });
        }
    }
}

type NewProjectileFilter = (With<Interpolated>, Without<HasProjectileVisual>);

fn spawn_projectile_visuals(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    new_projectiles: Query<(Entity, &ProjectileState), NewProjectileFilter>,
) {
    for (sim_entity, proj) in &new_projectiles {
        let (radius, base_color, emissive) = match proj.ability {
            AbilityId::Fireball => (
                0.30,
                Color::srgb(1.0, 0.55, 0.14),
                LinearRgba::new(4.5, 1.5, 0.2, 1.0),
            ),
            _ => (
                0.22,
                Color::srgb(0.45, 0.90, 1.0),
                LinearRgba::new(0.8, 3.0, 4.5, 1.0),
            ),
        };
        let mesh = meshes.add(Sphere::new(radius));
        let mat = materials.add(StandardMaterial {
            base_color,
            emissive,
            unlit: true,
            ..default()
        });
        commands.spawn((
            Name::new("ProjectileVisual"),
            ProjectileVisual { sim_entity },
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            Transform::from_translation(proj.position),
        ));
        commands.entity(sim_entity).insert(HasProjectileVisual);
    }
}

fn update_projectile_visuals(
    mut commands: Commands,
    sim_projectiles: Query<&ProjectileState>,
    mut visuals: Query<(Entity, &ProjectileVisual, &mut Transform)>,
) {
    for (visual_entity, visual, mut tf) in &mut visuals {
        if let Ok(state) = sim_projectiles.get(visual.sim_entity) {
            tf.translation = state.position;
        } else {
            commands.entity(visual_entity).despawn();
        }
    }
}

fn spawn_combat_event_vfx(
    mut commands: Commands,
    feed: Res<ClientCombatFeed>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    if feed.frame_events.is_empty() {
        return;
    }

    for ev in &feed.frame_events {
        match ev.kind {
            CombatEventKind::MeleeCleave {
                origin, yaw, range, ..
            } => {
                let forward = forward_from_yaw(yaw);
                let center = origin + forward * (range * 0.52) + Vec3::Y * 0.18;
                let mesh = meshes.add(Cuboid::new(range * 1.15, 0.10, 0.45));
                let mat = materials.add(StandardMaterial {
                    base_color: Color::srgba(1.0, 0.82, 0.28, 0.88),
                    emissive: LinearRgba::new(3.4, 2.2, 0.4, 1.0),
                    alpha_mode: AlphaMode::Blend,
                    unlit: true,
                    ..default()
                });
                commands.spawn((
                    CleaveArcVfx {
                        elapsed: 0.0,
                        duration: 0.20,
                    },
                    Mesh3d(mesh),
                    MeshMaterial3d(mat),
                    Transform::from_translation(center).with_rotation(Quat::from_rotation_y(yaw)),
                ));
            }
            CombatEventKind::GroundAoeBurst {
                center,
                radius,
                is_heal,
                ..
            } => {
                let (base_color, emissive) = if is_heal {
                    (
                        Color::srgba(0.25, 0.96, 0.48, 0.9),
                        LinearRgba::new(0.4, 3.0, 0.9, 1.0),
                    )
                } else {
                    (
                        Color::srgba(0.70, 0.35, 1.0, 0.9),
                        LinearRgba::new(2.0, 0.6, 3.8, 1.0),
                    )
                };
                let mesh = meshes.add(Torus::new(0.08, 1.0));
                let mat = materials.add(StandardMaterial {
                    base_color,
                    emissive,
                    unlit: true,
                    ..default()
                });
                commands.spawn((
                    ExpandingRingVfx {
                        elapsed: 0.0,
                        duration: 0.42,
                        start_scale: 0.5,
                        max_scale: radius,
                    },
                    Mesh3d(mesh),
                    MeshMaterial3d(mat),
                    Transform::from_translation(center + Vec3::Y * 0.14)
                        .with_scale(Vec3::new(0.5, 1.0, 0.5)),
                ));
            }
            CombatEventKind::ProjectileImpact { ability, position } => {
                let (base_color, emissive) = if ability == AbilityId::Fireball {
                    (
                        Color::srgba(1.0, 0.48, 0.12, 0.9),
                        LinearRgba::new(4.2, 1.4, 0.2, 1.0),
                    )
                } else {
                    (
                        Color::srgba(0.45, 0.90, 1.0, 0.9),
                        LinearRgba::new(0.8, 2.8, 4.2, 1.0),
                    )
                };
                let mesh = meshes.add(Torus::new(0.08, 0.65));
                let mat = materials.add(StandardMaterial {
                    base_color,
                    emissive,
                    unlit: true,
                    ..default()
                });
                commands.spawn((
                    ExpandingRingVfx {
                        elapsed: 0.0,
                        duration: 0.25,
                        start_scale: 0.35,
                        max_scale: 1.8,
                    },
                    Mesh3d(mesh),
                    MeshMaterial3d(mat),
                    Transform::from_translation(position),
                ));
            }
            CombatEventKind::AbilityHit { .. }
            | CombatEventKind::NpcMeleeHit { .. }
            | CombatEventKind::CastInterrupted { .. }
            | CombatEventKind::UnitDied { .. }
            | CombatEventKind::UnitRespawned { .. } => {}
        }
    }
}

fn animate_vfx(
    mut commands: Commands,
    time: Res<Time>,
    mut rings: Query<(Entity, &mut ExpandingRingVfx, &mut Transform)>,
    mut cleaves: Query<(Entity, &mut CleaveArcVfx, &mut Transform), Without<ExpandingRingVfx>>,
) {
    let dt = time.delta_secs();

    for (entity, mut ring, mut tf) in &mut rings {
        ring.elapsed += dt;
        let t = (ring.elapsed / ring.duration).clamp(0.0, 1.0);
        let scale = ring.start_scale + (ring.max_scale - ring.start_scale) * t;
        tf.scale = Vec3::new(scale, 1.0, scale);
        if ring.elapsed >= ring.duration {
            commands.entity(entity).despawn();
        }
    }

    for (entity, mut cleave, mut tf) in &mut cleaves {
        cleave.elapsed += dt;
        let t = (cleave.elapsed / cleave.duration).clamp(0.0, 1.0);
        tf.scale = Vec3::new(0.75 + 0.45 * t, 1.0 - 0.8 * t, 1.0 + 0.6 * t);
        if cleave.elapsed >= cleave.duration {
            commands.entity(entity).despawn();
        }
    }
}
