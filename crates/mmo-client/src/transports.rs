//! Client-side rendering for deterministic moving platforms & transports (elevators, lifts, and
//! multi-deck ships) synchronized to `lightyear`'s `LocalTimeline` with smooth `overstep_fraction`
//! sub-frame interpolation (ADR-021).

use std::collections::HashMap;

use bevy::prelude::*;
use lightyear::prelude::LocalTimeline;
use mmo_protocol::{CharacterState, TransportId};
use mmo_sim::{
    SIM_TICK_RATE_HZ, TransportGeometryManifest, TransportPose, ZoneManifest,
    evaluate_transport_pose,
};

use crate::occlusion::OcclusionCutoutTarget;

/// System set in `Update` where transport visual transforms and `RenderedTransportPoses` refresh
/// before character visuals, camera, and cursor aiming consume them.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransportVisualSet;

/// Current frame's sub-frame interpolated pose for every moving transport in the zone.
///
/// Consumed by `CharacterVisualsPlugin` and `TargetingAndCombatInputPlugin` so both local
/// `Predicted` and remote `Interpolated` riders stay locked 1:1 to moving decks with zero
/// visual sliding under latency.
#[derive(Resource, Debug, Default, Clone)]
pub struct RenderedTransportPoses(pub HashMap<TransportId, TransportPose>);

impl RenderedTransportPoses {
    /// Resolves a `CharacterState` into its exact rendered `(world_pos, world_yaw)` for this frame,
    /// anchoring riders to the transport's current sub-frame deck pose.
    #[must_use]
    pub fn resolve_character_pose(&self, state: &CharacterState) -> (Vec3, f32) {
        if let Some(tid) = state.standing_on
            && let Some(pose) = self.0.get(&tid)
        {
            return (
                pose.transform_point(state.transport_local_pos),
                (pose.yaw + state.transport_local_yaw).rem_euclid(std::f32::consts::TAU),
            );
        }
        (state.position, state.yaw)
    }
}

/// Marker component placed on the root visual entity of each deterministic moving transport.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TransportVisual {
    pub transport_id: TransportId,
}

/// Spawns visual meshes (compound boxes or prepared `.glb` scenes) for every transport declared in
/// `ZoneManifest` and smoothly animates them at continuous simulation time `(T - 1) + overstep`.
pub struct TransportVisualsPlugin;

impl Plugin for TransportVisualsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RenderedTransportPoses>()
            .add_systems(Startup, spawn_transport_visuals)
            .add_systems(Update, update_transport_visuals.in_set(TransportVisualSet));
    }
}

fn spawn_transport_visuals(
    mut commands: Commands,
    manifest: Res<ZoneManifest>,
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut rendered: ResMut<RenderedTransportPoses>,
) {
    rendered.0.clear();
    let hz = f64::from(SIM_TICK_RATE_HZ);

    for transport in &manifest.transports {
        let initial_pose = evaluate_transport_pose(transport, 0.0, hz);
        rendered.0.insert(transport.id, initial_pose);

        match &transport.geometry {
            TransportGeometryManifest::CompoundBoxes { parts } => {
                commands
                    .spawn((
                        Name::new(format!("TransportVisual-{}", transport.name)),
                        OcclusionCutoutTarget,
                        TransportVisual {
                            transport_id: transport.id,
                        },
                        initial_pose.to_transform(),
                        Visibility::Visible,
                    ))
                    .with_children(|parent| {
                        for part in parts {
                            let mesh = meshes.add(Cuboid::new(
                                part.half_extents[0] * 2.0,
                                part.half_extents[1] * 2.0,
                                part.half_extents[2] * 2.0,
                            ));
                            let [r, g, b, a] = part.color_rgba;
                            let mat = materials.add(StandardMaterial {
                                base_color: Color::srgba(r, g, b, a),
                                perceptual_roughness: 0.72,
                                metallic: 0.06,
                                ..default()
                            });
                            let node_name = if part.cutaway_roof {
                                Name::new("DeckRoof")
                            } else {
                                Name::new(part.name.clone())
                            };
                            parent.spawn((
                                node_name,
                                Mesh3d(mesh),
                                MeshMaterial3d(mat),
                                Transform::from_translation(Vec3::from_array(part.offset)),
                            ));
                        }
                    });
            }
            TransportGeometryManifest::MeshAsset { visual_asset, .. } => {
                let scene_handle =
                    asset_server.load(GltfAssetLabel::Scene(0).from_asset(visual_asset.clone()));
                commands.spawn((
                    Name::new(format!("TransportVisual-{}", transport.name)),
                    OcclusionCutoutTarget,
                    TransportVisual {
                        transport_id: transport.id,
                    },
                    WorldAssetRoot(scene_handle),
                    initial_pose.to_transform(),
                ));
            }
        }
    }
}

fn update_transport_visuals(
    timeline: Option<Res<LocalTimeline>>,
    fixed_time: Res<Time<Fixed>>,
    manifest: Res<ZoneManifest>,
    mut rendered: ResMut<RenderedTransportPoses>,
    mut visuals: Query<(&TransportVisual, &mut Transform)>,
) {
    let base_tick = timeline.map_or(0.0, |tl| f64::from(tl.tick().0));
    let alpha = f64::from(fixed_time.overstep_fraction());
    // Align with CharacterVisual interpolation window `lerp(tick T-1, tick T, alpha)` so
    // transports and local predicted riders share the exact same sub-frame timestamp.
    let render_tick = (base_tick - 1.0).max(0.0) + alpha;
    let hz = f64::from(SIM_TICK_RATE_HZ);

    for transport in &manifest.transports {
        let pose = evaluate_transport_pose(transport, render_tick, hz);
        rendered.0.insert(transport.id, pose);
    }

    for (visual, mut tf) in &mut visuals {
        if let Some(pose) = rendered.0.get(&visual.transport_id) {
            tf.translation = pose.translation;
            tf.rotation = pose.rotation;
        }
    }
}
