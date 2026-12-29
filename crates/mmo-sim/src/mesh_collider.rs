use std::path::{Path, PathBuf};

use avian3d::prelude::*;
use bevy::prelude::*;
use gltf::mesh::Mode;
use thiserror::Error;

use crate::movement::GameLayer;

/// Strips Windows verbatim path prefixes (`\\?\UNC\...` -> `\\...`, `\\?\...` -> `...`)
/// returned by `std::fs::canonicalize()` on Windows.
///
/// Win32 does not normalize forward slashes `/` to `\` in verbatim paths, so keeping `\\?\`
/// breaks joining forward-slash asset paths (e.g. `"models/props/cave/cave.glb"`) in `mmo-sim`
/// and Bevy's `FileAssetReader`—especially for a native Windows client reading from a WSL2
/// workspace (`\\wsl.localhost\...`).
fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path;
    };
    if let Some(unc_rest) = raw.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc_rest}"));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

/// Resolves the workspace/runtime `assets/` directory as an **absolute** path.
///
/// Returning an absolute path is critical because Bevy's `FileAssetReader` joins relative
/// `AssetPlugin::file_path` values onto `CARGO_MANIFEST_DIR` (e.g. `crates/mmo-client`), whereas
/// `std::fs` resolves them relative to the current working directory. An absolute path guarantees
/// that `mmo-sim` (`.col.glb`) and `mmo-client` (`.glb`) always read from the exact same root.
#[must_use]
pub fn resolve_assets_dir() -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(env_dir) = std::env::var_os("MMO_ASSETS_DIR") {
        candidates.push(PathBuf::from(env_dir));
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("assets"));
    }
    // Walk up from the executable (covers both packaged binaries next to `assets/` and
    // cross-compiled binaries under `target/<triple>/<profile>/[deps]/` where compile-time
    // `CARGO_MANIFEST_DIR` is a host path from another OS, e.g. WSL2 -> Windows).
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(6) {
            candidates.push(ancestor.join("assets"));
        }
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets"));

    for candidate in candidates {
        if candidate.is_dir() {
            let resolved = candidate.canonicalize().unwrap_or(candidate);
            return strip_windows_verbatim_prefix(resolved);
        }
    }

    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

/// Resolves a relative asset path (e.g. `"models/props/cave/cave.col.glb"`) under `assets/`.
#[must_use]
pub fn resolve_asset_path(rel_path: impl AsRef<Path>) -> PathBuf {
    resolve_assets_dir().join(rel_path)
}

/// Marker component for static triangle-mesh world collision entities loaded from `.col.glb`
/// assets (caves, overhangs, props, or full heightmap-free landscapes).
#[derive(Component, Debug, Default)]
pub struct WorldStaticMesh;

/// Errors returned while loading or validating a headless `.col.glb` collision mesh.
#[derive(Debug, Error)]
pub enum MeshColliderError {
    #[error("failed to read collision mesh file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse glTF/GLB document: {0}")]
    GltfParse(#[from] gltf::Error),
    #[error("GLB file is missing its binary buffer chunk")]
    MissingBinaryChunk,
    #[error("collision mesh contains a non-finite vertex position ({0:?})")]
    NonFiniteVertex(Vec3),
    #[error(
        "collision mesh contains an out-of-bounds vertex index {index} (vertex count: {vertex_count})"
    )]
    InvalidIndex { index: u32, vertex_count: usize },
    #[error("collision mesh contains an unsupported primitive topology: {0:?}")]
    UnsupportedPrimitiveMode(Mode),
    #[error("collision mesh contains zero valid triangles")]
    EmptyGeometry,
}

/// Pure, render-free triangle mesh extracted from a prepared `.col.glb` file for `avian3d`.
#[derive(Debug, Clone, PartialEq)]
pub struct StaticCollisionMesh {
    pub vertices: Vec<Vec3>,
    pub indices: Vec<[u32; 3]>,
}

impl StaticCollisionMesh {
    #[must_use]
    pub fn from_parts(vertices: Vec<Vec3>, indices: Vec<[u32; 3]>) -> Self {
        Self { vertices, indices }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.indices.len()
    }

    /// Validates vertex finiteness, index bounds, and non-empty triangle count.
    pub fn validate(&self) -> Result<(), MeshColliderError> {
        if self.indices.is_empty() {
            return Err(MeshColliderError::EmptyGeometry);
        }
        for &v in &self.vertices {
            if !v.is_finite() {
                return Err(MeshColliderError::NonFiniteVertex(v));
            }
        }
        let vertex_count = self.vertices.len();
        for tri in &self.indices {
            for &idx in tri {
                if idx as usize >= vertex_count {
                    return Err(MeshColliderError::InvalidIndex {
                        index: idx,
                        vertex_count,
                    });
                }
            }
        }
        Ok(())
    }

    /// Builds an `avian3d` static `Collider::trimesh` from this validated collision mesh.
    pub fn to_collider(&self) -> Result<Collider, MeshColliderError> {
        self.validate()?;
        Ok(Collider::trimesh(
            self.vertices.clone(),
            self.indices.clone(),
        ))
    }
}

/// Loads and validates a prepared `.col.glb` collision mesh from disk without any GPU/render deps.
pub fn load_glb_collision_mesh(
    path: impl AsRef<Path>,
) -> Result<StaticCollisionMesh, MeshColliderError> {
    let bytes = std::fs::read(path)?;
    parse_glb_collision_mesh(&bytes)
}

/// Parses a prepared binary glTF 2.0 (`.glb`) payload into a unified `StaticCollisionMesh`,
/// applying node hierarchy transforms and correcting triangle winding for mirrored nodes.
pub fn parse_glb_collision_mesh(bytes: &[u8]) -> Result<StaticCollisionMesh, MeshColliderError> {
    let gltf = gltf::Gltf::from_slice(bytes)?;
    let blob = gltf
        .blob
        .as_deref()
        .ok_or(MeshColliderError::MissingBinaryChunk)?;

    let mut vertices = Vec::new();
    let mut indices = Vec::new();

    if let Some(scene) = gltf.default_scene().or_else(|| gltf.scenes().next()) {
        for node in scene.nodes() {
            collect_node_meshes(&node, Mat4::IDENTITY, blob, &mut vertices, &mut indices)?;
        }
    } else {
        // Fallback for GLB files without an explicit scene block: iterate all meshes at identity.
        for mesh in gltf.meshes() {
            append_mesh(&mesh, Mat4::IDENTITY, blob, &mut vertices, &mut indices)?;
        }
    }

    let result = StaticCollisionMesh { vertices, indices };
    result.validate()?;
    Ok(result)
}

fn collect_node_meshes(
    node: &gltf::Node<'_>,
    parent_transform: Mat4,
    blob: &[u8],
    out_vertices: &mut Vec<Vec3>,
    out_indices: &mut Vec<[u32; 3]>,
) -> Result<(), MeshColliderError> {
    let local = Mat4::from_cols_array_2d(&node.transform().matrix());
    let world = parent_transform * local;

    if let Some(mesh) = node.mesh() {
        append_mesh(&mesh, world, blob, out_vertices, out_indices)?;
    }

    for child in node.children() {
        collect_node_meshes(&child, world, blob, out_vertices, out_indices)?;
    }
    Ok(())
}

fn append_mesh(
    mesh: &gltf::Mesh<'_>,
    world_transform: Mat4,
    blob: &[u8],
    out_vertices: &mut Vec<Vec3>,
    out_indices: &mut Vec<[u32; 3]>,
) -> Result<(), MeshColliderError> {
    let flip_winding = world_transform.determinant() < 0.0;

    for primitive in mesh.primitives() {
        let mode = primitive.mode();
        if !matches!(
            mode,
            Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
        ) {
            return Err(MeshColliderError::UnsupportedPrimitiveMode(mode));
        }

        let reader = primitive.reader(|buffer| match buffer.source() {
            gltf::buffer::Source::Bin => Some(blob),
            gltf::buffer::Source::Uri(_) => None,
        });

        let Some(positions_iter) = reader.read_positions() else {
            continue;
        };

        let base_vertex = out_vertices.len() as u32;
        let mut local_vertex_count = 0usize;
        for pos in positions_iter {
            let world_pos = world_transform.transform_point3(Vec3::from_array(pos));
            if !world_pos.is_finite() {
                return Err(MeshColliderError::NonFiniteVertex(world_pos));
            }
            out_vertices.push(world_pos);
            local_vertex_count += 1;
        }

        let raw_indices: Vec<u32> = match reader.read_indices() {
            Some(iter) => iter.into_u32().collect(),
            None => (0..local_vertex_count as u32).collect(),
        };

        for &idx in &raw_indices {
            if idx as usize >= local_vertex_count {
                return Err(MeshColliderError::InvalidIndex {
                    index: idx,
                    vertex_count: local_vertex_count,
                });
            }
        }

        let push_tri = |a: u32, b: u32, c: u32, dst: &mut Vec<[u32; 3]>| {
            if a == b || b == c || a == c {
                return;
            }
            let tri = if flip_winding {
                [base_vertex + a, base_vertex + c, base_vertex + b]
            } else {
                [base_vertex + a, base_vertex + b, base_vertex + c]
            };
            dst.push(tri);
        };

        match mode {
            Mode::Triangles => {
                for &[a, b, c] in raw_indices.as_chunks::<3>().0 {
                    push_tri(a, b, c, out_indices);
                }
            }
            Mode::TriangleStrip => {
                for (i, window) in raw_indices.windows(3).enumerate() {
                    if i % 2 == 0 {
                        push_tri(window[0], window[1], window[2], out_indices);
                    } else {
                        push_tri(window[1], window[0], window[2], out_indices);
                    }
                }
            }
            Mode::TriangleFan => {
                if let Some(&first) = raw_indices.first() {
                    for window in raw_indices[1..].windows(2) {
                        push_tri(first, window[0], window[1], out_indices);
                    }
                }
            }
            _ => unreachable!("topology validated above"),
        }
    }

    Ok(())
}

/// Spawns a static `avian3d::Collider::trimesh` at origin on `GameLayer::WorldStatic`.
pub fn spawn_trimesh_collider(
    commands: &mut Commands,
    mesh: &StaticCollisionMesh,
) -> Result<Entity, MeshColliderError> {
    spawn_trimesh_collider_at(commands, mesh, Transform::default())
}

/// Spawns a static `avian3d::Collider::trimesh` at `transform` on `GameLayer::WorldStatic` so
/// `step_character` and skillshot/LoS spatial queries collide against caves, overhangs, and
/// full-mesh landscapes identically on server and client.
pub fn spawn_trimesh_collider_at(
    commands: &mut Commands,
    mesh: &StaticCollisionMesh,
    transform: Transform,
) -> Result<Entity, MeshColliderError> {
    let collider = mesh.to_collider()?;
    Ok(commands
        .spawn((
            WorldStaticMesh,
            RigidBody::Static,
            collider,
            CollisionLayers::new(GameLayer::WorldStatic, LayerMask::ALL),
            transform,
        ))
        .id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_windows_verbatim_prefix_handles_unc_drive_and_unix_paths() {
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from(
                r"\\?\UNC\wsl.localhost\Ubuntu\home\user\mmo\assets"
            )),
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home\user\mmo\assets")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from(r"\\?\C:\dev\mmo\assets")),
            PathBuf::from(r"C:\dev\mmo\assets")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from("/home/user/mmo/assets")),
            PathBuf::from("/home/user/mmo/assets")
        );
    }
}
