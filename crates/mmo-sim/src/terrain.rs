use avian3d::prelude::*;
use bevy::prelude::*;

use crate::mesh_collider::{
    StaticCollisionMesh, load_glb_collision_mesh, resolve_asset_path, spawn_trimesh_collider,
    spawn_trimesh_collider_at,
};
use crate::movement::GameLayer;

pub const DEFAULT_WORLD_SEED: u64 = 1337;
pub const SPAWN_RING_SLOTS: usize = 12;
pub const SPAWN_RING_RADIUS: f32 = 3.0;

/// Static axis-aligned geometric obstacle placed deterministically on the landscape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticObstacle {
    pub center: Vec3,
    pub half_extents: Vec3,
}

/// Prepared static 3D prop (visual `.glb` + headless `.col.glb`) placed identically in `mmo-sim`
/// and `mmo-client`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticPropPlacement {
    pub name: &'static str,
    /// Asset path relative to `assets/` for client visual `.glb`.
    pub visual_asset: &'static str,
    /// Asset path relative to `assets/` for shared `mmo-sim` collision `.col.glb`.
    pub collision_asset: &'static str,
    pub position: Vec3,
    pub yaw: f32,
}

/// Deterministic landscape parameters shared identically between server and client.
#[derive(Resource, Debug, Clone)]
pub struct WorldTerrainConfig {
    pub seed: u64,
    pub size_x: f32,
    pub size_z: f32,
    pub subdivisions_x: usize,
    pub subdivisions_z: usize,
}

impl WorldTerrainConfig {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            size_x: 128.0,
            size_z: 128.0,
            subdivisions_x: 64,
            subdivisions_z: 64,
        }
    }

    /// Deterministic height function used for both physics heightfields and client mesh generation.
    /// Keeps a flat central plaza (`r < 12m`) transitioning smoothly into gentle walkable rolling hills.
    #[must_use]
    pub fn sample_height(&self, x: f32, z: f32) -> f32 {
        let dist = (x * x + z * z).sqrt();
        // Smoothstep from 0.0 at r <= 12m to 1.0 at r >= 22m
        let t = ((dist - 12.0) / 10.0).clamp(0.0, 1.0);
        let plaza_blend = t * t * (3.0 - 2.0 * t);

        let phase_a = ((self.seed % 997) as f32) * 0.01;
        let phase_b = (((self.seed / 997) % 991) as f32) * 0.01;

        let hills = (x * 0.06 + phase_a).sin() * 2.4
            + (z * 0.055 + phase_b).cos() * 2.2
            + ((x + z) * 0.035 + phase_a).sin() * 1.4;

        let mut height = hills * plaza_blend;

        // Smoothly flatten the north entrance approach (x in [-7, 7], z in [-22, -12]) to y = 0.0
        // and recess the cave interior footprint (x in [-6.5, 6.5], z in [-38, -22]) to y = -0.35
        // so the procedural heightfield never pokes through the cave's mesh floor.
        let smoothstep = |edge0: f32, edge1: f32, v: f32| -> f32 {
            let s = ((v - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
            s * s * (3.0 - 2.0 * s)
        };
        let approach_x = 1.0 - smoothstep(6.0, 12.0, x.abs());
        let approach_z = smoothstep(-44.0, -37.0, z) * (1.0 - smoothstep(-15.0, -10.0, z));
        let flatten_mask = (approach_x * approach_z).clamp(0.0, 1.0);
        height *= 1.0 - flatten_mask;

        let interior_x = 1.0 - smoothstep(5.5, 9.0, x.abs());
        let interior_z = smoothstep(-41.0, -37.0, z) * (1.0 - smoothstep(-21.5, -19.0, z));
        let recess_mask = (interior_x * interior_z).clamp(0.0, 1.0);
        height -= 0.35 * recess_mask;

        height
    }

    /// Returns the deterministic grid of heights formatted for `avian3d`'s `Collider::heightfield`.
    ///
    /// Note on `avian3d 0.8` / `parry3d 0.31` layout:
    /// `parry3d::shape::HeightField` stores heights in column-major `Array2` indexed as `(iz, ix)`
    /// (`flat_index = iz + ix * nrows`), while `avian3d::Collider::heightfield` flattens
    /// `Vec<Vec<f32>>` outer-then-inner. Keeping `subdivisions_x == subdivisions_z` and iterating
    /// outer over `X` and inner over `Z` ensures exact alignment between `sample_height(x, z)` and
    /// the physics heightfield collider.
    #[must_use]
    pub fn build_height_grid(&self) -> Vec<Vec<f32>> {
        assert_eq!(
            self.subdivisions_x, self.subdivisions_z,
            "avian3d Collider::heightfield flattening requires square subdivision counts"
        );
        let cols_x = self.subdivisions_x + 1;
        let rows_z = self.subdivisions_z + 1;
        let half_x = self.size_x * 0.5;
        let half_z = self.size_z * 0.5;

        let mut heights = Vec::with_capacity(cols_x);
        for ix in 0..cols_x {
            let x = -half_x + (ix as f32 / self.subdivisions_x as f32) * self.size_x;
            let mut col = Vec::with_capacity(rows_z);
            for iz in 0..rows_z {
                let z = -half_z + (iz as f32 / self.subdivisions_z as f32) * self.size_z;
                col.push(self.sample_height(x, z));
            }
            heights.push(col);
        }
        heights
    }

    /// Returns a guaranteed obstacle-free ground position `(x, ground_y, z)` on a circular
    /// spawn ring inside the flat central plaza (`r = 3.0m`, well clear of all static obstacles).
    #[must_use]
    pub fn spawn_point_for_slot(&self, slot: usize) -> Vec3 {
        let angle =
            (slot % SPAWN_RING_SLOTS) as f32 * (std::f32::consts::TAU / SPAWN_RING_SLOTS as f32);
        let x = SPAWN_RING_RADIUS * angle.cos();
        let z = SPAWN_RING_RADIUS * angle.sin();
        Vec3::new(x, self.sample_height(x, z), z)
    }

    /// Deterministic simple geometric obstacles around the central plaza.
    #[must_use]
    pub fn static_obstacles(&self) -> Vec<StaticObstacle> {
        vec![
            // Tall blocking wall east of spawn (x = 8..10) to test wall stopping/sliding
            StaticObstacle {
                center: Vec3::new(9.0, 2.0, 0.0),
                half_extents: Vec3::new(1.0, 2.0, 4.0),
            },
            // Low walkable step west of spawn (height = 0.30m <= STEP_HEIGHT)
            StaticObstacle {
                center: Vec3::new(-6.0, 0.15, 0.0),
                half_extents: Vec3::new(1.5, 0.15, 3.0),
            },
            // Decorative pillars framing the plaza
            StaticObstacle {
                center: Vec3::new(0.0, 2.5, -10.0),
                half_extents: Vec3::new(1.0, 2.5, 1.0),
            },
            StaticObstacle {
                center: Vec3::new(-9.0, 2.0, 8.0),
                half_extents: Vec3::new(1.2, 2.0, 1.2),
            },
        ]
    }

    /// Prepared static `.glb` / `.col.glb` props placed deterministically in the PoC zone.
    #[must_use]
    pub fn static_props(&self) -> Vec<StaticPropPlacement> {
        vec![StaticPropPlacement {
            name: "NorthCave",
            visual_asset: "models/props/cave/cave.glb",
            collision_asset: "models/props/cave/cave.col.glb",
            position: Vec3::new(0.0, 0.0, -22.0),
            yaw: 0.0,
        }]
    }
}

impl Default for WorldTerrainConfig {
    fn default() -> Self {
        Self::new(DEFAULT_WORLD_SEED)
    }
}

/// Configures what static world collision geometry `MmoSimPlugin` spawns at startup.
///
/// Defaults to the procedural PoC heightfield + obstacles when not inserted, while allowing any
/// zone to add `.col.glb` caves/props or run **100% pure static triangle meshes** with no
/// heightfield at all (ADR-016, ADR-019).
#[derive(Resource, Debug, Default, Clone)]
pub enum WorldGeometrySource {
    /// Procedural PoC heightfield + static cuboid obstacles (default).
    #[default]
    ProceduralPoC,
    /// Procedural PoC heightfield/obstacles plus additional `.col.glb` static meshes (caves/props).
    ProceduralWithMeshes(Vec<StaticCollisionMesh>),
    /// Pure static triangle-mesh landscape(s) loaded from `.col.glb` — zero heightfield.
    TrimeshOnly(Vec<StaticCollisionMesh>),
}

#[derive(Component, Debug, Default)]
pub struct WorldTerrain;

#[derive(Component, Debug, Default)]
pub struct WorldObstacle;

pub fn spawn_world_geometry(
    mut commands: Commands,
    config: Res<WorldTerrainConfig>,
    source: Option<Res<WorldGeometrySource>>,
) {
    let spawn_procedural = |commands: &mut Commands| {
        let heights = config.build_height_grid();
        let scale = Vec3::new(config.size_x, 1.0, config.size_z);
        let terrain_collider = Collider::heightfield(heights, scale);

        commands.spawn((
            WorldTerrain,
            RigidBody::Static,
            terrain_collider,
            CollisionLayers::new(GameLayer::WorldStatic, LayerMask::ALL),
            Transform::default(),
        ));

        for obstacle in config.static_obstacles() {
            commands.spawn((
                WorldObstacle,
                RigidBody::Static,
                Collider::cuboid(
                    obstacle.half_extents.x * 2.0,
                    obstacle.half_extents.y * 2.0,
                    obstacle.half_extents.z * 2.0,
                ),
                CollisionLayers::new(GameLayer::WorldStatic, LayerMask::ALL),
                Transform::from_translation(obstacle.center),
            ));
        }

        for prop in config.static_props() {
            let col_path = resolve_asset_path(prop.collision_asset);
            let mesh = load_glb_collision_mesh(&col_path).unwrap_or_else(|err| {
                panic!(
                    "failed to load collision mesh '{}' for prop '{}' ({}): {err}",
                    prop.collision_asset,
                    prop.name,
                    col_path.display()
                )
            });
            let transform = Transform::from_translation(prop.position)
                .with_rotation(Quat::from_rotation_y(prop.yaw));
            spawn_trimesh_collider_at(commands, &mesh, transform).unwrap_or_else(|err| {
                panic!(
                    "failed to build trimesh collider for prop '{}': {err}",
                    prop.name
                )
            });
        }
    };

    match source.as_deref() {
        None | Some(WorldGeometrySource::ProceduralPoC) => spawn_procedural(&mut commands),
        Some(WorldGeometrySource::ProceduralWithMeshes(meshes)) => {
            spawn_procedural(&mut commands);
            for mesh in meshes {
                spawn_trimesh_collider(&mut commands, mesh)
                    .expect("valid static collision mesh in ProceduralWithMeshes");
            }
        }
        Some(WorldGeometrySource::TrimeshOnly(meshes)) => {
            for mesh in meshes {
                spawn_trimesh_collider(&mut commands, mesh)
                    .expect("valid static collision mesh in TrimeshOnly");
            }
        }
    }
}
