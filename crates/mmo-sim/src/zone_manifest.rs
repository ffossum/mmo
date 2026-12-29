//! Shared plain-text `.ron` zone manifest schema loaded identically by `mmo-sim`, `mmo-server`,
//! and `mmo-client` (ADR-021).
//!
//! Keeps all zone data strictly render-free and ECS-agnostic so headless Zone Servers only load
//! collision geometry, NPC spawns, and deterministic transport paths while desktop clients load
//! matching visual `.glb` assets, procedural terrain visuals, lights, and transport meshes.

use std::collections::HashSet;
use std::path::Path;

use bevy::prelude::*;
use mmo_protocol::{Faction, TelegraphShape, TransportId, ZoneId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::mesh_collider::resolve_asset_path;
use crate::terrain::{DEFAULT_WORLD_SEED, SPAWN_RING_RADIUS, SPAWN_RING_SLOTS, WorldTerrainConfig};

/// Default relative asset path for Zone 1's manifest under `assets/`.
pub const DEFAULT_ZONE_MANIFEST_ASSET: &str = "zones/zone_01/zone.ron";

/// Errors returned while loading or validating a plain-text `.ron` zone manifest.
#[derive(Debug, Error)]
pub enum ZoneManifestError {
    #[error("failed to read zone manifest '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse RON zone manifest '{path}': {source}")]
    RonParse {
        path: String,
        #[source]
        source: Box<ron::error::SpannedError>,
    },
    #[error("invalid zone manifest: {0}")]
    Validation(String),
}

/// Top-level data-driven zone definition shared across `mmo-sim`, `mmo-server`, and `mmo-client`.
#[derive(Resource, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneManifest {
    pub zone_id: ZoneId,
    pub name: String,
    pub terrain: TerrainManifest,
    #[serde(default)]
    pub static_obstacles: Vec<StaticObstacleManifest>,
    #[serde(default)]
    pub static_props: Vec<StaticPropManifest>,
    #[serde(default)]
    pub lights: Vec<ZoneLightManifest>,
    #[serde(default)]
    pub npcs: Vec<NpcSpawnManifest>,
    #[serde(default)]
    pub transports: Vec<TransportManifest>,
}

/// Terrain & player spawn source for a zone (supports heightfields or 100% static trimeshes per ADR-016).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TerrainManifest {
    ProceduralPoC {
        #[serde(default = "default_world_seed")]
        seed: u64,
        size_x: f32,
        size_z: f32,
        subdivisions: usize,
        #[serde(default = "default_spawn_ring_radius")]
        spawn_ring_radius: f32,
        #[serde(default = "default_spawn_ring_slots")]
        spawn_ring_slots: usize,
    },
    TrimeshOnly {
        collision_assets: Vec<String>,
        #[serde(default)]
        visual_assets: Vec<String>,
        spawn_points: Vec<[f32; 3]>,
    },
}

fn default_world_seed() -> u64 {
    DEFAULT_WORLD_SEED
}

fn default_spawn_ring_radius() -> f32 {
    SPAWN_RING_RADIUS
}

fn default_spawn_ring_slots() -> usize {
    SPAWN_RING_SLOTS
}

fn default_obstacle_color() -> [f32; 4] {
    [0.58, 0.56, 0.52, 1.0]
}

fn default_true() -> bool {
    true
}

fn default_npc_move_speed_scale() -> f32 {
    0.78
}

/// Static axis-aligned geometric box obstacle (shared collision in `mmo-sim` + mesh in `mmo-client`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StaticObstacleManifest {
    pub name: String,
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
    #[serde(default = "default_obstacle_color")]
    pub color_rgba: [f32; 4],
}

/// Prepared static 3D prop pairing a client `.glb` visual with a shared `.col.glb` collision mesh.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StaticPropManifest {
    pub name: String,
    pub visual_asset: String,
    pub collision_asset: String,
    pub position: [f32; 3],
    #[serde(default)]
    pub yaw_deg: f32,
}

impl StaticPropManifest {
    #[must_use]
    pub fn position_vec3(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    #[must_use]
    pub fn yaw_rad(&self) -> f32 {
        self.yaw_deg.to_radians()
    }
}

/// Client-only point light placement (ignored by headless `mmo-server`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneLightManifest {
    pub name: String,
    pub position: [f32; 3],
    pub color_rgb: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    #[serde(default)]
    pub shadows: bool,
}

/// Serializable attack telegraph shape (angles authored in degrees for human readability).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum TelegraphManifest {
    Circle { radius: f32 },
    Cone { range: f32, half_angle_deg: f32 },
}

impl From<TelegraphManifest> for TelegraphShape {
    fn from(value: TelegraphManifest) -> Self {
        match value {
            TelegraphManifest::Circle { radius } => TelegraphShape::Circle { radius },
            TelegraphManifest::Cone {
                range,
                half_angle_deg,
            } => TelegraphShape::Cone {
                range,
                half_angle_rad: half_angle_deg.to_radians(),
            },
        }
    }
}

/// Server-authoritative NPC spawn definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NpcSpawnManifest {
    pub name: String,
    pub archetype: String,
    pub faction: Faction,
    pub color_rgba: [f32; 4],
    pub position: [f32; 2],
    #[serde(default)]
    pub y_override: Option<f32>,
    #[serde(default)]
    pub yaw_deg: f32,
    pub max_hp: u32,
    #[serde(default)]
    pub aggro_radius: f32,
    #[serde(default)]
    pub leash_radius: f32,
    #[serde(default)]
    pub attack_damage: u32,
    #[serde(default)]
    pub attack_range: f32,
    pub attack_interval_ticks: u16,
    #[serde(default)]
    pub windup_ticks: u16,
    pub telegraph: TelegraphManifest,
    #[serde(default = "default_npc_move_speed_scale")]
    pub move_speed_scale: f32,
}

/// Single local-space cuboid part inside a compound transport (elevator deck, ship hull, stairs,
/// railings, overhead deck roof, or decorative non-solid mast/sail).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransportBoxPart {
    pub name: String,
    pub offset: [f32; 3],
    pub half_extents: [f32; 3],
    pub color_rgba: [f32; 4],
    /// When `true` (default), included in `mmo-sim`'s compound kinematic collider.
    #[serde(default = "default_true")]
    pub solid: bool,
    /// When `true`, client tags this mesh for automatic roof cutaway when standing underneath.
    #[serde(default)]
    pub cutaway_roof: bool,
}

/// Collision + visual geometry specification for a moving transport.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TransportGeometryManifest {
    /// Multi-part geometric compound box transport (ideal for PoC elevators and multi-deck ships).
    CompoundBoxes { parts: Vec<TransportBoxPart> },
    /// Prepared `.glb` visual + `.col.glb` collision trimesh transport.
    MeshAsset {
        visual_asset: String,
        collision_asset: String,
    },
}

/// Single waypoint along a looping transport route (e.g. a harbor/sky ship circuit).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransportWaypoint {
    pub position: [f32; 3],
    /// Optional explicit heading in degrees at this waypoint; if omitted, aligns along travel heading.
    #[serde(default)]
    pub yaw_deg: Option<f32>,
    /// Travel duration in seconds from this waypoint to the next waypoint.
    pub travel_secs: f32,
    /// Dwell pause in seconds while docked at this waypoint before departing.
    #[serde(default)]
    pub dwell_secs: f32,
}

/// Deterministic cyclic motion path evaluated purely from `(TransportId, tick)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TransportPathManifest {
    /// Smooth ease-in-out shuttle oscillating between `bottom` and `top` with top/bottom dwell pauses.
    Elevator {
        bottom: [f32; 3],
        top: [f32; 3],
        #[serde(default)]
        yaw_deg: f32,
        travel_secs: f32,
        #[serde(default)]
        dwell_bottom_secs: f32,
        #[serde(default)]
        dwell_top_secs: f32,
    },
    /// Closed looping multi-waypoint route with per-waypoint dwell pauses and smooth heading turns.
    WaypointLoop { waypoints: Vec<TransportWaypoint> },
}

/// Deterministic moving platform / transport definition shared by server and client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransportManifest {
    pub id: TransportId,
    pub name: String,
    pub geometry: TransportGeometryManifest,
    pub path: TransportPathManifest,
}

impl ZoneManifest {
    /// Loads and validates a `.ron` zone manifest from an asset path relative to `assets/`.
    pub fn load_asset(rel_path: impl AsRef<Path>) -> Result<Self, ZoneManifestError> {
        let abs = resolve_asset_path(rel_path);
        Self::load_path(&abs)
    }

    /// Loads and validates the default Zone 1 manifest (`assets/zones/zone_01/zone.ron`).
    pub fn load_default_zone() -> Result<Self, ZoneManifestError> {
        Self::load_asset(DEFAULT_ZONE_MANIFEST_ASSET)
    }

    /// Loads and validates a `.ron` zone manifest from an explicit filesystem path.
    pub fn load_path(path: impl AsRef<Path>) -> Result<Self, ZoneManifestError> {
        let path_ref = path.as_ref();
        let contents =
            std::fs::read_to_string(path_ref).map_err(|source| ZoneManifestError::Io {
                path: path_ref.display().to_string(),
                source,
            })?;
        Self::from_ron_str(&contents, &path_ref.display().to_string())
    }

    /// Parses and validates a zone manifest from a RON string.
    pub fn from_ron_str(source: &str, label: &str) -> Result<Self, ZoneManifestError> {
        let options = ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME);
        let manifest: Self =
            options
                .from_str(source)
                .map_err(|err| ZoneManifestError::RonParse {
                    path: label.to_string(),
                    source: Box::new(err),
                })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Validates all structural invariants (finite floats, positive sizes/durations, unique IDs).
    pub fn validate(&self) -> Result<(), ZoneManifestError> {
        if self.name.trim().is_empty() {
            return Err(ZoneManifestError::Validation(
                "zone name must not be empty".to_string(),
            ));
        }

        match &self.terrain {
            TerrainManifest::ProceduralPoC {
                size_x,
                size_z,
                subdivisions,
                spawn_ring_radius,
                spawn_ring_slots,
                ..
            } => {
                if !size_x.is_finite() || *size_x <= 0.0 || !size_z.is_finite() || *size_z <= 0.0 {
                    return Err(ZoneManifestError::Validation(
                        "procedural terrain size_x and size_z must be positive finite numbers"
                            .to_string(),
                    ));
                }
                if *subdivisions < 2 {
                    return Err(ZoneManifestError::Validation(
                        "procedural terrain subdivisions must be >= 2".to_string(),
                    ));
                }
                if !spawn_ring_radius.is_finite()
                    || *spawn_ring_radius < 0.0
                    || *spawn_ring_slots == 0
                {
                    return Err(ZoneManifestError::Validation(
                        "spawn_ring_radius must be >= 0 and spawn_ring_slots >= 1".to_string(),
                    ));
                }
            }
            TerrainManifest::TrimeshOnly {
                collision_assets,
                spawn_points,
                ..
            } => {
                if collision_assets.is_empty() {
                    return Err(ZoneManifestError::Validation(
                        "TrimeshOnly zone must declare at least one collision_asset".to_string(),
                    ));
                }
                if spawn_points.is_empty() {
                    return Err(ZoneManifestError::Validation(
                        "TrimeshOnly zone must declare at least one spawn_point".to_string(),
                    ));
                }
                for pt in spawn_points {
                    ensure_finite_vec3(*pt, "spawn_point")?;
                }
            }
        }

        for obs in &self.static_obstacles {
            ensure_finite_vec3(obs.center, &format!("obstacle '{}' center", obs.name))?;
            ensure_positive_vec3(
                obs.half_extents,
                &format!("obstacle '{}' half_extents", obs.name),
            )?;
        }

        for prop in &self.static_props {
            if prop.collision_asset.trim().is_empty() {
                return Err(ZoneManifestError::Validation(format!(
                    "static prop '{}' has empty collision_asset",
                    prop.name
                )));
            }
            ensure_finite_vec3(prop.position, &format!("prop '{}' position", prop.name))?;
            if !prop.yaw_deg.is_finite() {
                return Err(ZoneManifestError::Validation(format!(
                    "prop '{}' has non-finite yaw_deg",
                    prop.name
                )));
            }
        }

        for light in &self.lights {
            ensure_finite_vec3(light.position, &format!("light '{}' position", light.name))?;
            if !light.intensity.is_finite()
                || light.intensity < 0.0
                || !light.range.is_finite()
                || light.range <= 0.0
            {
                return Err(ZoneManifestError::Validation(format!(
                    "light '{}' must have finite non-negative intensity and positive range",
                    light.name
                )));
            }
        }

        for npc in &self.npcs {
            if npc.name.trim().is_empty() || npc.max_hp == 0 {
                return Err(ZoneManifestError::Validation(format!(
                    "npc '{}' must have a non-empty name and max_hp > 0",
                    npc.name
                )));
            }
            if !npc.position[0].is_finite() || !npc.position[1].is_finite() {
                return Err(ZoneManifestError::Validation(format!(
                    "npc '{}' has non-finite position",
                    npc.name
                )));
            }
            if let Some(y) = npc.y_override
                && !y.is_finite()
            {
                return Err(ZoneManifestError::Validation(format!(
                    "npc '{}' has non-finite y_override",
                    npc.name
                )));
            }
        }

        let mut seen_transport_ids = HashSet::new();
        for transport in &self.transports {
            if transport.name.trim().is_empty() {
                return Err(ZoneManifestError::Validation(
                    "transport name must not be empty".to_string(),
                ));
            }
            if !seen_transport_ids.insert(transport.id) {
                return Err(ZoneManifestError::Validation(format!(
                    "duplicate TransportId {} in zone manifest '{}'",
                    transport.id, self.name
                )));
            }

            match &transport.geometry {
                TransportGeometryManifest::CompoundBoxes { parts } => {
                    if !parts.iter().any(|p| p.solid) {
                        return Err(ZoneManifestError::Validation(format!(
                            "transport '{}' must have at least one solid part",
                            transport.name
                        )));
                    }
                    for part in parts {
                        ensure_finite_vec3(
                            part.offset,
                            &format!("transport '{}' part '{}' offset", transport.name, part.name),
                        )?;
                        ensure_positive_vec3(
                            part.half_extents,
                            &format!(
                                "transport '{}' part '{}' half_extents",
                                transport.name, part.name
                            ),
                        )?;
                    }
                }
                TransportGeometryManifest::MeshAsset {
                    collision_asset, ..
                } => {
                    if collision_asset.trim().is_empty() {
                        return Err(ZoneManifestError::Validation(format!(
                            "transport '{}' has empty collision_asset",
                            transport.name
                        )));
                    }
                }
            }

            match &transport.path {
                TransportPathManifest::Elevator {
                    bottom,
                    top,
                    yaw_deg,
                    travel_secs,
                    dwell_bottom_secs,
                    dwell_top_secs,
                } => {
                    ensure_finite_vec3(*bottom, &format!("elevator '{}' bottom", transport.name))?;
                    ensure_finite_vec3(*top, &format!("elevator '{}' top", transport.name))?;
                    if !yaw_deg.is_finite()
                        || !travel_secs.is_finite()
                        || *travel_secs <= 0.0
                        || !dwell_bottom_secs.is_finite()
                        || *dwell_bottom_secs < 0.0
                        || !dwell_top_secs.is_finite()
                        || *dwell_top_secs < 0.0
                    {
                        return Err(ZoneManifestError::Validation(format!(
                            "elevator '{}' has invalid timing or yaw parameters",
                            transport.name
                        )));
                    }
                }
                TransportPathManifest::WaypointLoop { waypoints } => {
                    if waypoints.len() < 2 {
                        return Err(ZoneManifestError::Validation(format!(
                            "waypoint transport '{}' must have at least 2 waypoints",
                            transport.name
                        )));
                    }
                    for (idx, wp) in waypoints.iter().enumerate() {
                        ensure_finite_vec3(
                            wp.position,
                            &format!("transport '{}' waypoint[{idx}]", transport.name),
                        )?;
                        if let Some(yaw) = wp.yaw_deg
                            && !yaw.is_finite()
                        {
                            return Err(ZoneManifestError::Validation(format!(
                                "transport '{}' waypoint[{idx}] has non-finite yaw_deg",
                                transport.name
                            )));
                        }
                        if !wp.travel_secs.is_finite()
                            || wp.travel_secs <= 0.0
                            || !wp.dwell_secs.is_finite()
                            || wp.dwell_secs < 0.0
                        {
                            return Err(ZoneManifestError::Validation(format!(
                                "transport '{}' waypoint[{idx}] has invalid travel_secs or dwell_secs",
                                transport.name
                            )));
                        }
                    }
                }
            }
        }

        Ok(())
    }

    /// Builds a `WorldTerrainConfig` matching this manifest (with an optional seed override for tests).
    #[must_use]
    pub fn to_terrain_config(&self, seed_override: Option<u64>) -> WorldTerrainConfig {
        match &self.terrain {
            TerrainManifest::ProceduralPoC {
                seed,
                size_x,
                size_z,
                subdivisions,
                spawn_ring_radius,
                spawn_ring_slots,
            } => WorldTerrainConfig {
                seed: seed_override.unwrap_or(*seed),
                size_x: *size_x,
                size_z: *size_z,
                subdivisions_x: *subdivisions,
                subdivisions_z: *subdivisions,
                spawn_ring_radius: *spawn_ring_radius,
                spawn_ring_slots: *spawn_ring_slots,
            },
            TerrainManifest::TrimeshOnly { .. } => {
                WorldTerrainConfig::new(seed_override.unwrap_or(DEFAULT_WORLD_SEED))
            }
        }
    }

    /// Returns a deterministic spawn position `(x, ground_y, z)` for `slot`.
    #[must_use]
    pub fn spawn_point_for_slot(&self, slot: usize, terrain: &WorldTerrainConfig) -> Vec3 {
        match &self.terrain {
            TerrainManifest::ProceduralPoC { .. } => terrain.spawn_point_for_slot(slot),
            TerrainManifest::TrimeshOnly { spawn_points, .. } => {
                let pt = spawn_points[slot % spawn_points.len()];
                Vec3::from_array(pt)
            }
        }
    }

    /// Finds a transport definition by its `TransportId`.
    #[must_use]
    pub fn transport_by_id(&self, id: TransportId) -> Option<&TransportManifest> {
        self.transports.iter().find(|t| t.id == id)
    }
}

fn ensure_finite_vec3(v: [f32; 3], label: &str) -> Result<(), ZoneManifestError> {
    if v.iter().all(|c| c.is_finite()) {
        Ok(())
    } else {
        Err(ZoneManifestError::Validation(format!(
            "{label} contains non-finite coordinates ({v:?})"
        )))
    }
}

fn ensure_positive_vec3(v: [f32; 3], label: &str) -> Result<(), ZoneManifestError> {
    if v.iter().all(|c| c.is_finite() && *c > 0.0) {
        Ok(())
    } else {
        Err(ZoneManifestError::Validation(format!(
            "{label} must contain positive finite dimensions ({v:?})"
        )))
    }
}
