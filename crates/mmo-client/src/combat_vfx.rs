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
use crate::net::{IncomingCombatEvent, LocalPlayerEntity};
use crate::targeting::CrosshairAimState;
use crate::world::PlayerUnderRoof;

#[derive(Component)]
struct GroundAimPreviewRing;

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
    base_width: f32,
}

/// Pre-allocated GPU meshes & materials shared across all transient combat VFX, projectiles,
/// ground aim previews, and enemy attack telegraphs (zero per-cast GPU asset allocations).
#[derive(Resource)]
struct CombatVfxAssets {
    // Ground aim preview
    aim_neutral_mat: Handle<StandardMaterial>,
    aim_heal_mat: Handle<StandardMaterial>,
    // Enemy telegraphs
    circle_outer_mesh: Handle<Mesh>,
    circle_fill_mesh: Handle<Mesh>,
    cone_mesh: Handle<Mesh>,
    telegraph_outer_mat: Handle<StandardMaterial>,
    telegraph_fill_mat: Handle<StandardMaterial>,
    // Projectiles
    fireball_mesh: Handle<Mesh>,
    fireball_mat: Handle<StandardMaterial>,
    bolt_mesh: Handle<Mesh>,
    bolt_mat: Handle<StandardMaterial>,
    // Transient impact/cleave/AoE VFX
    cleave_unit_mesh: Handle<Mesh>,
    cleave_mat: Handle<StandardMaterial>,
    aoe_ring_mesh: Handle<Mesh>,
    aoe_heal_mat: Handle<StandardMaterial>,
    aoe_damage_mat: Handle<StandardMaterial>,
    impact_ring_mesh: Handle<Mesh>,
    impact_fire_mat: Handle<StandardMaterial>,
    impact_bolt_mat: Handle<StandardMaterial>,
}

/// Renders live ground-aim ring previews, replicated 3D skillshot projectile orbs,
/// filling red enemy attack telegraphs (cones & circles), melee cleave sweeps, ground AoE bursts,
/// and projectile impacts using cached GPU assets and Bevy observers/messages.
pub struct CombatVfxPlugin;

impl Plugin for CombatVfxPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_vfx_assets_and_preview)
            .add_systems(
                Update,
                (
                    update_ground_aim_preview,
                    sync_enemy_telegraph_visuals,
                    sync_projectile_transforms,
                    spawn_combat_event_vfx,
                    animate_vfx,
                ),
            )
            .add_observer(on_interpolated_added_for_projectile)
            .add_observer(on_projectile_state_added);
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

fn setup_vfx_assets_and_preview(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let aim_neutral_mat = materials.add(StandardMaterial {
        base_color: Color::srgba(0.95, 0.85, 0.35, 0.72),
        emissive: LinearRgba::new(2.2, 1.8, 0.5, 1.0),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        ..default()
    });
    let aim_heal_mat = materials.add(StandardMaterial {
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
        MeshMaterial3d(aim_neutral_mat.clone()),
        Transform::default(),
        Visibility::Hidden,
    ));

    let assets = CombatVfxAssets {
        aim_neutral_mat,
        aim_heal_mat,
        circle_outer_mesh: meshes.add(Torus::new(0.06, 1.0)),
        circle_fill_mesh: meshes.add(Cylinder::new(1.0, 0.02)),
        cone_mesh: meshes.add(build_cone_sector_mesh(50.0_f32.to_radians(), 18)),
        telegraph_outer_mat: materials.add(StandardMaterial {
            base_color: Color::srgba(0.96, 0.16, 0.14, 0.34),
            emissive: LinearRgba::new(1.2, 0.12, 0.10, 1.0),
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            cull_mode: None,
            ..default()
        }),
        telegraph_fill_mat: materials.add(StandardMaterial {
            base_color: Color::srgba(1.0, 0.24, 0.16, 0.68),
            emissive: LinearRgba::new(2.6, 0.32, 0.16, 1.0),
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            cull_mode: None,
            ..default()
        }),
        fireball_mesh: meshes.add(Sphere::new(0.30)),
        fireball_mat: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.55, 0.14),
            emissive: LinearRgba::new(4.5, 1.5, 0.2, 1.0),
            unlit: true,
            ..default()
        }),
        bolt_mesh: meshes.add(Sphere::new(0.22)),
        bolt_mat: materials.add(StandardMaterial {
            base_color: Color::srgb(0.45, 0.90, 1.0),
            emissive: LinearRgba::new(0.8, 3.0, 4.5, 1.0),
            unlit: true,
            ..default()
        }),
        cleave_unit_mesh: meshes.add(Cuboid::new(1.15, 0.10, 0.45)),
        cleave_mat: materials.add(StandardMaterial {
            base_color: Color::srgba(1.0, 0.82, 0.28, 0.88),
            emissive: LinearRgba::new(3.4, 2.2, 0.4, 1.0),
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            ..default()
        }),
        aoe_ring_mesh: meshes.add(Torus::new(0.08, 1.0)),
        aoe_heal_mat: materials.add(StandardMaterial {
            base_color: Color::srgba(0.25, 0.96, 0.48, 0.9),
            emissive: LinearRgba::new(0.4, 3.0, 0.9, 1.0),
            unlit: true,
            ..default()
        }),
        aoe_damage_mat: materials.add(StandardMaterial {
            base_color: Color::srgba(0.70, 0.35, 1.0, 0.9),
            emissive: LinearRgba::new(2.0, 0.6, 3.8, 1.0),
            unlit: true,
            ..default()
        }),
        impact_ring_mesh: meshes.add(Torus::new(0.08, 0.65)),
        impact_fire_mat: materials.add(StandardMaterial {
            base_color: Color::srgba(1.0, 0.48, 0.12, 0.9),
            emissive: LinearRgba::new(4.2, 1.4, 0.2, 1.0),
            unlit: true,
            ..default()
        }),
        impact_bolt_mat: materials.add(StandardMaterial {
            base_color: Color::srgba(0.45, 0.90, 1.0, 0.9),
            emissive: LinearRgba::new(0.8, 2.8, 4.2, 1.0),
            unlit: true,
            ..default()
        }),
    };

    commands.insert_resource(assets);
}

#[allow(clippy::type_complexity)]
fn update_ground_aim_preview(
    aim_state: Res<CrosshairAimState>,
    assets: Res<CombatVfxAssets>,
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
        mat.0 = assets.aim_heal_mat.clone();
        AbilityId::LesserHeal.spec().radius
    } else {
        mat.0 = assets.aim_neutral_mat.clone();
        0.55
    };

    tf.translation = aim_state.clamped_ground_point + Vec3::Y * 0.08;
    tf.scale = Vec3::new(radius, 1.0, radius);
    *vis = Visibility::Visible;
}

/// Synchronizes ground-hugging red wind-up telegraphs with replicated `EnemyTelegraph` components,
/// suppressing telegraphs for enemies hidden on cut-away upper stories.
fn sync_enemy_telegraph_visuals(
    mut commands: Commands,
    assets: Res<CombatVfxAssets>,
    under_roof: Option<Res<PlayerUnderRoof>>,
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
    for (owner_entity, tel_comp) in &telegraphs {
        let Some(active) = tel_comp.0 else {
            continue;
        };
        if under_roof
            .as_deref()
            .is_some_and(|roof| roof.is_entity_hidden(owner_entity))
        {
            continue;
        }
        active_owners.insert(owner_entity, active);
    }

    // Despawn visuals whose telegraph ended or whose owner despawned.
    for (owner, (tracker, outer, fill, _)) in &visual_by_owner {
        if !active_owners.contains_key(owner) {
            commands.entity(*outer).despawn();
            commands.entity(*fill).despawn();
            commands.entity(*tracker).despawn();
        }
    }

    for (owner, active) in active_owners {
        let progress = (f32::from(active.elapsed_ticks) / f32::from(active.total_ticks.max(1)))
            .clamp(0.05, 1.0);
        let ground_y = active.origin.y - CHARACTER_HALF_HEIGHT + 0.06;
        let base_pos = Vec3::new(active.origin.x, ground_y, active.origin.z);
        let rot = Quat::from_rotation_y(active.yaw);

        let (is_cone, radius) = match active.shape {
            TelegraphShape::Cone { range, .. } => (true, range),
            TelegraphShape::Circle { radius } => (false, radius),
        };

        let existing_pair = visual_by_owner.get(&owner).copied();
        let (outer_ent, fill_ent) = match existing_pair {
            Some((_, outer, fill, prev_cone)) if prev_cone == is_cone => (outer, fill),
            _ => {
                if let Some((tracker, outer, fill, _)) = existing_pair {
                    commands.entity(outer).despawn();
                    commands.entity(fill).despawn();
                    commands.entity(tracker).despawn();
                }
                let (outer_mesh, fill_mesh) = if is_cone {
                    (assets.cone_mesh.clone(), assets.cone_mesh.clone())
                } else {
                    (
                        assets.circle_outer_mesh.clone(),
                        assets.circle_fill_mesh.clone(),
                    )
                };
                let outer = commands
                    .spawn((
                        Name::new("EnemyTelegraphOuter"),
                        Mesh3d(outer_mesh),
                        MeshMaterial3d(assets.telegraph_outer_mat.clone()),
                        Transform::from_translation(base_pos).with_rotation(rot),
                    ))
                    .id();
                let fill = commands
                    .spawn((
                        Name::new("EnemyTelegraphFill"),
                        Mesh3d(fill_mesh),
                        MeshMaterial3d(assets.telegraph_fill_mat.clone()),
                        Transform::from_translation(base_pos + Vec3::Y * 0.02).with_rotation(rot),
                    ))
                    .id();
                commands.spawn(EnemyTelegraphVisual {
                    owner_sim_entity: owner,
                    outer_entity: outer,
                    fill_entity: fill,
                    is_cone,
                });
                (outer, fill)
            }
        };

        if let Ok(mut tf) = transforms.get_mut(outer_ent) {
            tf.translation = base_pos;
            tf.rotation = rot;
            tf.scale = Vec3::new(radius, 1.0, radius);
        }
        if let Ok(mut tf) = transforms.get_mut(fill_ent) {
            let fill_r = radius * progress;
            tf.translation = base_pos + Vec3::Y * 0.025;
            tf.rotation = rot;
            tf.scale = Vec3::new(fill_r, 1.0, fill_r);
        }
    }
}

/// Attaches cached projectile orb visuals directly onto replicated `Interpolated` `ProjectileState`
/// entities regardless of whether `lightyear` inserts `Interpolated` before `ProjectileState`
/// (history-delayed interpolation) or in the same spawn batch.
fn attach_projectile_visual(
    entity: Entity,
    commands: &mut Commands,
    assets: &CombatVfxAssets,
    projectiles: &Query<&ProjectileState, (With<Interpolated>, Without<Mesh3d>)>,
) {
    let Ok(proj) = projectiles.get(entity) else {
        return;
    };

    let (mesh, mat) = match proj.ability {
        AbilityId::Fireball => (assets.fireball_mesh.clone(), assets.fireball_mat.clone()),
        _ => (assets.bolt_mesh.clone(), assets.bolt_mat.clone()),
    };

    commands.entity(entity).insert((
        Name::new("ProjectileVisual"),
        Mesh3d(mesh),
        MeshMaterial3d(mat),
        Transform::from_translation(proj.position),
    ));
}

fn on_interpolated_added_for_projectile(
    trigger: On<Add<Interpolated>>,
    mut commands: Commands,
    assets: Res<CombatVfxAssets>,
    projectiles: Query<&ProjectileState, (With<Interpolated>, Without<Mesh3d>)>,
) {
    attach_projectile_visual(trigger.entity, &mut commands, &assets, &projectiles);
}

fn on_projectile_state_added(
    trigger: On<Add<ProjectileState>>,
    mut commands: Commands,
    assets: Res<CombatVfxAssets>,
    projectiles: Query<&ProjectileState, (With<Interpolated>, Without<Mesh3d>)>,
) {
    attach_projectile_visual(trigger.entity, &mut commands, &assets, &projectiles);
}

fn sync_projectile_transforms(
    mut projectiles: Query<(&ProjectileState, &mut Transform), With<Interpolated>>,
) {
    for (state, mut tf) in &mut projectiles {
        tf.translation = state.position;
    }
}

fn spawn_combat_event_vfx(
    mut commands: Commands,
    assets: Res<CombatVfxAssets>,
    mut events: MessageReader<IncomingCombatEvent>,
) {
    for IncomingCombatEvent(ev) in events.read() {
        match ev.kind {
            CombatEventKind::MeleeCleave {
                origin, yaw, range, ..
            } => {
                let forward = forward_from_yaw(yaw);
                let center = origin + forward * (range * 0.52) + Vec3::Y * 0.18;
                commands.spawn((
                    CleaveArcVfx {
                        elapsed: 0.0,
                        duration: 0.20,
                        base_width: range,
                    },
                    Mesh3d(assets.cleave_unit_mesh.clone()),
                    MeshMaterial3d(assets.cleave_mat.clone()),
                    Transform::from_translation(center)
                        .with_rotation(Quat::from_rotation_y(yaw))
                        .with_scale(Vec3::new(range * 0.75, 1.0, 1.0)),
                ));
            }
            CombatEventKind::GroundAoeBurst {
                center,
                radius,
                is_heal,
                ..
            } => {
                let mat = if is_heal {
                    assets.aoe_heal_mat.clone()
                } else {
                    assets.aoe_damage_mat.clone()
                };
                commands.spawn((
                    ExpandingRingVfx {
                        elapsed: 0.0,
                        duration: 0.42,
                        start_scale: 0.5,
                        max_scale: radius,
                    },
                    Mesh3d(assets.aoe_ring_mesh.clone()),
                    MeshMaterial3d(mat),
                    Transform::from_translation(center + Vec3::Y * 0.14)
                        .with_scale(Vec3::new(0.5, 1.0, 0.5)),
                ));
            }
            CombatEventKind::ProjectileImpact { ability, position } => {
                let mat = if ability == AbilityId::Fireball {
                    assets.impact_fire_mat.clone()
                } else {
                    assets.impact_bolt_mat.clone()
                };
                commands.spawn((
                    ExpandingRingVfx {
                        elapsed: 0.0,
                        duration: 0.25,
                        start_scale: 0.35,
                        max_scale: 1.8,
                    },
                    Mesh3d(assets.impact_ring_mesh.clone()),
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
        tf.scale = Vec3::new(
            cleave.base_width * (0.75 + 0.45 * t),
            1.0 - 0.8 * t,
            1.0 + 0.6 * t,
        );
        if cleave.elapsed >= cleave.duration {
            commands.entity(entity).despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::IncomingCombatEvent;
    use mmo_protocol::EntityId;

    #[test]
    fn projectile_visual_attaches_when_projectile_state_arrives_after_interpolated() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_resource::<CrosshairAimState>()
            .init_resource::<LocalPlayerEntity>()
            .add_message::<IncomingCombatEvent>()
            .add_plugins(CombatVfxPlugin);
        app.finish();
        app.cleanup();
        app.update();

        // Mirror lightyear_interpolation: entity gets `Interpolated` first, then `ProjectileState`
        // is materialized on a subsequent frame once the interpolation timeline reaches its tick.
        let proj_entity = app.world_mut().spawn(Interpolated).id();
        app.update();
        assert!(
            app.world().get::<Mesh3d>(proj_entity).is_none(),
            "no mesh should attach before ProjectileState arrives"
        );

        let pos = Vec3::new(1.0, 2.0, -3.0);
        app.world_mut()
            .entity_mut(proj_entity)
            .insert(ProjectileState {
                ability: AbilityId::Fireball,
                owner_id: EntityId::new(1),
                position: pos,
                velocity: Vec3::NEG_Z * 24.0,
            });
        app.update();

        assert!(
            app.world().get::<Mesh3d>(proj_entity).is_some(),
            "cached Fireball Mesh3d must attach when ProjectileState is added to Interpolated entity"
        );
        assert!(
            app.world()
                .get::<MeshMaterial3d<StandardMaterial>>(proj_entity)
                .is_some(),
            "cached Fireball material must attach"
        );
        assert_eq!(
            app.world()
                .get::<Transform>(proj_entity)
                .unwrap()
                .translation,
            pos
        );
    }
}
