# Asset Pipeline & Blender Export Conventions

Authoritative workflow for preparing, versioning, and loading 3D meshes, zone collision geometry, and runtime assets across `mmo-client` and headless `mmo-server` (ADR-019).

---

## 1. Repository & Git LFS Policy

- **Source art stays in the companion `mmo-assets` repository (`ffossum/mmo-assets`, cloned at `../mmo-assets`):** Raw `.blend` projects, shared rigs, animations, high-poly sculpts, Substance/Photoshop/Krita files, UI sources, and uncompressed audio masters live together in `mmo-assets` (tracked via Git LFS). Keeping source assets out of this code repository keeps `mmo` fast to clone, diff, and test while keeping cross-linked Blender assets in one coherent source graph. See `../mmo-assets/README.md` and `../mmo-assets/docs/CONVENTIONS.md` for source folder layout and authoring rules.
- **Prepared runtime assets live in `assets/` via Git LFS:** Game-ready `.glb`, `.ktx2`, `.png`, audio, and font binaries are tracked in [`.gitattributes`](../.gitattributes) with Git LFS so every Git commit is self-contained and reproducible (`git checkout <sha> && cargo run` always has matching code + meshes + colliders).
- **Text manifests stay in regular Git:** Zone layouts, spawn tables, and metadata (`.ron`, `.toml`) are plain text and never tracked in LFS so changes remain reviewable in standard Git diffs.
- **One-time contributor setup:**
  ```bash
  git lfs install
  ```

---

## 2. Directory Layout

```text
assets/
  zones/
    <zone_name>/
      zone.ron             # Plain Git text: ZoneId, spawns, NPC placements, visual + collision paths
      landscape.glb        # Git LFS: client visual mesh (materials, UVs, lighting details)
      landscape.col.glb    # Git LFS: simplified geometry-only collision trimesh (server + client)
  models/
    characters/            # Git LFS: player & NPC visual .glb assets
    props/                 # Git LFS: reusable static props (.glb + optional .col.glb)
  textures/                # Git LFS: shared standalone textures (prefer .ktx2 or embedded in .glb)
  audio/                   # Git LFS: game-ready .ogg SFX, music, and ambience
```

### Source → Runtime Export Mapping (`../mmo-assets` → `assets/`)

| Source (`../mmo-assets/`) | Prepared Runtime Export (`assets/`) | Consumer |
| :--- | :--- | :--- |
| `environments/zones/<zone>/` (`Visual` collection) | `zones/<zone>/landscape.glb` | `mmo-client` |
| `environments/zones/<zone>/` (`Collision` collection) | `zones/<zone>/landscape.col.glb` | `mmo-sim` (server + client) |
| `characters/humanoid/`, `characters/creatures/<name>/` | `models/characters/<name>.glb` | `mmo-client` |
| `environments/kits/<kit>/`, `environments/props/<prop>/` | `models/props/<name>.glb` (+ optional `.col.glb`) | `mmo-client` (+ `mmo-sim`) |
| `shared/textures/`, `vfx/`, `ui/` | `textures/<category>/<name>.ktx2` (or `.png`) | `mmo-client` |
| `audio/sfx/`, `audio/music/`, `audio/ambience/` | `audio/<category>/<name>.ogg` | `mmo-client` |

---

## 3. Visual vs. Headless Collision Meshes (Server Authority Invariant)

Because `mmo-sim` and `mmo-server` are **strictly headless** (zero `bevy_render`, `bevy_winit`, or `bevy_gltf` dependencies), visual meshes and physics collision meshes are explicitly separated:

| Asset Role | Naming | Loaded By | Loader | Contents |
| :--- | :--- | :--- | :--- | :--- |
| **Visual Mesh** | `<name>.glb` | `mmo-client` only | Bevy `Gltf` (`bevy_gltf`) | Materials, textures, bevels, foliage, animation rigs |
| **Collision Mesh** | `<name>.col.glb` | **`mmo-sim`** (both `mmo-server` and `mmo-client`) | Pure-Rust `gltf` crate → `avian3d::Collider::trimesh` | Simplified, clean, geometry-only static triangles (caves, overhangs, cliffs, floors, solid walls—zero textures or materials) |

- **Single physics source of truth:** Both server and client load the exact same `*.col.glb` through `mmo_sim::mesh_collider`, guaranteeing identical client-side prediction and server collision—whether a zone uses a heightfield + cave/prop meshes or is **100% static triangle mesh with no heightfield at all** (ADR-016).
- **Lean server deployments:** Production Zone Server containers only need `*.col.glb` and plain-text zone manifests—no textures, materials, or high-poly visual geometry.

---

## 4. Blender Export Checklist (`.blend` → `.glb` / `.col.glb`)

Author both visual and collision geometry inside the same `.blend` file using two collections (`Visual` and `Collision`), then export each collection separately using Blender's built-in **glTF 2.0 (`.glb`)** exporter:

1. **Units & Scale:** `1 Blender unit = 1 meter` (characters are `1.8 m` tall, `0.4 m` capsule radius). Always run **Object → Apply → All Transforms (`Ctrl+A`)** before exporting so scale is `(1, 1, 1)`.
2. **Orientation:** Keep **`+Y Up`** checked in the glTF exporter. Face character/prop fronts toward **`-Z`** in glTF/Bevy space (Blender `-Y` exports to glTF `-Z`).
3. **Origin:** Place grounded characters and props with origin `(0, 0, 0)` at feet/base. Place zone terrain/cave meshes in zone-local coordinates `(0, 0, 0)` matching `(ZoneId, Vec3)`.
4. **Collision Mesh Export (`*.col.glb`):**
   - Select only the `Collision` collection and check **Limit to: Selected Objects** (or Active Collection).
   - Enable **Apply Modifiers**.
   - Disable **UVs**, **Normals**, **Materials**, **Animations**, and **Skinning** — `mmo-sim` only needs triangle positions & indices, keeping `.col.glb` files tiny.
   - Keep collision geometry simple and clean (no decorative grass, tiny trim bevels, or zero-area slivers that could snag kinematic capsules).
   - Ensure consistent outward-facing normals (solid floors/ceilings/walls), especially for cave ceilings and overhangs.
   - For multi-story buildings, keep `.col.glb` roof footprints flush with exterior walls (leave overhanging eaves visual-only in `<name>.glb`) so standing against an exterior wall never triggers indoor cutaway, and name visual upper-story/roof nodes `Cutaway_Y<meters>_<Label>` (e.g. `Cutaway_Y3.15_Story2`, `Cutaway_Y6.60_Roof`).

---

## 5. Automated Asset Validation

`mmo-sim` validates every committed `assets/**/*.col.glb` file during `cargo test -p mmo-sim`:
- Every `.col.glb` parses cleanly with the headless `gltf` loader.
- Every mesh produces non-empty triangles with finite `f32` vertices and valid in-bounds indices.
- No NaN/Inf transforms or degenerate empty collision files can accidentally ship to the server.
