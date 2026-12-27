use std::path::{Path, PathBuf};

use bevy::app::ScheduleRunnerPlugin;
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use mmo_protocol::{EntityId, Faction, InputCommand};
use mmo_sim::{
    CHARACTER_HALF_HEIGHT, CharacterState, DEFAULT_WORLD_SEED, MmoSimPlugin, NetEntityId,
    PendingInput, ProjectileStepOutcome, SIM_DT, SimTick, SpatialQuery, StaticCollisionMesh,
    UnitHitbox, WorldGeometrySource, clamp_ground_aim_point, has_line_of_sight,
    load_glb_collision_mesh, parse_glb_collision_mesh, raycast_crosshair_aim,
    step_projectile_segment, world_static_filter,
};

/// Encodes a spec-compliant binary glTF 2.0 (`.glb`) payload in memory with an optional node
/// transform matrix (column-major 4x4) for deterministic headless loader tests.
fn build_test_glb(
    vertices: &[[f32; 3]],
    indices: &[u32],
    node_matrix: Option<[f32; 16]>,
) -> Vec<u8> {
    let mut bin = Vec::new();
    for v in vertices {
        for &c in v {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let pos_byte_len = bin.len();
    for &idx in indices {
        bin.extend_from_slice(&idx.to_le_bytes());
    }
    let idx_byte_len = bin.len() - pos_byte_len;
    while bin.len() % 4 != 0 {
        bin.push(0);
    }

    let mut min_v = [f32::INFINITY; 3];
    let mut max_v = [f32::NEG_INFINITY; 3];
    for v in vertices {
        for i in 0..3 {
            min_v[i] = min_v[i].min(v[i]);
            max_v[i] = max_v[i].max(v[i]);
        }
    }

    let matrix_field = match node_matrix {
        Some(m) => format!(
            ",\"matrix\":[{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}]",
            m[0],
            m[1],
            m[2],
            m[3],
            m[4],
            m[5],
            m[6],
            m[7],
            m[8],
            m[9],
            m[10],
            m[11],
            m[12],
            m[13],
            m[14],
            m[15]
        ),
        None => String::new(),
    };

    let mut json = format!(
        "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\"scenes\":[{{\"nodes\":[0]}}],\
        \"nodes\":[{{\"mesh\":0{matrix_field}}}],\
        \"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0}},\"indices\":1}}]}}],\
        \"buffers\":[{{\"byteLength\":{}}}],\
        \"bufferViews\":[\
            {{\"buffer\":0,\"byteOffset\":0,\"byteLength\":{pos_byte_len},\"target\":34962}},\
            {{\"buffer\":0,\"byteOffset\":{pos_byte_len},\"byteLength\":{idx_byte_len},\"target\":34963}}\
        ],\
        \"accessors\":[\
            {{\"bufferView\":0,\"componentType\":5126,\"count\":{},\"type\":\"VEC3\",\"min\":[{},{},{}],\"max\":[{},{},{}]}},\
            {{\"bufferView\":1,\"componentType\":5125,\"count\":{},\"type\":\"SCALAR\"}}\
        ]}}",
        bin.len(),
        vertices.len(),
        min_v[0],
        min_v[1],
        min_v[2],
        max_v[0],
        max_v[1],
        max_v[2],
        indices.len()
    )
    .into_bytes();

    while json.len() % 4 != 0 {
        json.push(b' ');
    }

    let total_len = 12 + 8 + json.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total_len);
    // GLB header: magic ("glTF"), version (2), total byte length
    glb.extend_from_slice(&0x4654_6C67_u32.to_le_bytes());
    glb.extend_from_slice(&2_u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    // JSON chunk
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F_534A_u32.to_le_bytes());
    glb.extend_from_slice(&json);
    // BIN chunk
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E_4942_u32.to_le_bytes());
    glb.extend_from_slice(&bin);
    glb
}

/// Appends an axis-aligned solid slab `[min_x..max_x, min_y..max_y, min_z..max_z]` (12 triangles,
/// outward counter-clockwise normals) into raw vertex/index buffers.
fn append_box_mesh(
    verts: &mut Vec<[f32; 3]>,
    indices: &mut Vec<u32>,
    min: [f32; 3],
    max: [f32; 3],
) {
    let base = verts.len() as u32;
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    verts.extend_from_slice(&[
        [x0, y0, z0], // 0
        [x1, y0, z0], // 1
        [x1, y1, z0], // 2
        [x0, y1, z0], // 3
        [x0, y0, z1], // 4
        [x1, y0, z1], // 5
        [x1, y1, z1], // 6
        [x0, y1, z1], // 7
    ]);
    // 6 faces * 2 triangles (outward CCW)
    let faces: [[u32; 3]; 12] = [
        // Top (+Y)
        [3, 7, 6],
        [3, 6, 2],
        // Bottom (-Y)
        [0, 1, 5],
        [0, 5, 4],
        // Front (+Z)
        [4, 5, 6],
        [4, 6, 7],
        // Back (-Z)
        [1, 0, 3],
        [1, 3, 2],
        // Right (+X)
        [1, 2, 6],
        [1, 6, 5],
        // Left (-X)
        [0, 4, 7],
        [0, 7, 3],
    ];
    for tri in faces {
        indices.push(base + tri[0]);
        indices.push(base + tri[1]);
        indices.push(base + tri[2]);
    }
}

fn build_trimesh_only_sim_app(mesh: StaticCollisionMesh) -> App {
    let mut app = App::new();
    app.insert_resource(WorldGeometrySource::TrimeshOnly(vec![mesh]));
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoSimPlugin {
            world_seed: DEFAULT_WORLD_SEED,
        },
    ));
    let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
    app.finish();
    app.cleanup();
    app.update();
    app.update();
    app
}

fn step_ticks(app: &mut App, entity: Entity, input: InputCommand, ticks: usize) {
    for _ in 0..ticks {
        let before = app.world().resource::<SimTick>().0;
        app.world_mut()
            .entity_mut(entity)
            .insert(PendingInput(input));
        app.update();
        let after = app.world().resource::<SimTick>().0;
        assert_eq!(after.raw(), before.raw() + 1);
    }
}

#[test]
fn glb_loader_applies_node_transforms_and_fixes_mirrored_winding() {
    let verts = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]];
    let indices = [0, 1, 2];

    // Mirrored X scale (-2, 1, 1) + translation (10, 2, 0) -> negative determinant flips winding.
    let mirrored = Mat4::from_translation(Vec3::new(10.0, 2.0, 0.0))
        * Mat4::from_scale(Vec3::new(-2.0, 1.0, 1.0));
    let glb = build_test_glb(&verts, &indices, Some(mirrored.to_cols_array()));

    let parsed = parse_glb_collision_mesh(&glb).expect("valid mirrored GLB");
    assert_eq!(parsed.triangle_count(), 1);
    assert_eq!(parsed.vertices[0], Vec3::new(10.0, 2.0, 0.0));
    assert_eq!(parsed.vertices[1], Vec3::new(8.0, 2.0, 0.0));
    assert_eq!(parsed.vertices[2], Vec3::new(10.0, 2.0, -1.0));
    // Winding flipped from [0, 1, 2] to [0, 2, 1] to preserve outward +Y normal!
    assert_eq!(parsed.indices[0], [0, 2, 1]);
}

#[test]
fn heightmap_free_glb_cave_supports_walking_under_overhang_ceiling_block_and_rooftop() {
    // Build a 100% static-mesh cave landscape (NO heightfield!):
    // - Main floor slab: x in [-12, 12], y in [-1, 0], z in [-20, 8]
    // - Cave overhang / roof slab above z in [-14, -4]: underside ceiling at y = 2.6, walkable top at y = 3.2
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    append_box_mesh(
        &mut verts,
        &mut indices,
        [-12.0, -1.0, -20.0],
        [12.0, 0.0, 8.0],
    );
    append_box_mesh(
        &mut verts,
        &mut indices,
        [-8.0, 2.6, -14.0],
        [8.0, 3.2, -4.0],
    );

    let glb_bytes = build_test_glb(&verts, &indices, None);
    let collision_mesh = parse_glb_collision_mesh(&glb_bytes).expect("parse cave GLB");
    assert_eq!(collision_mesh.triangle_count(), 24);

    let mut app = build_trimesh_only_sim_app(collision_mesh);

    // 1. Spawn player outside cave at z = 2.0, walk into the cave under the y = 2.6 overhang (to z ~ -9).
    let cave_walker_start = CharacterState::standing_at(0.0, 0.0, 2.0, 0.0);
    let cave_walker = app
        .world_mut()
        .spawn((
            NetEntityId(EntityId(1)),
            cave_walker_start,
            PendingInput::default(),
            Transform::from_translation(cave_walker_start.position),
        ))
        .id();

    step_ticks(
        &mut app,
        cave_walker,
        InputCommand {
            move_forward: 1.0,
            yaw: 0.0,
            ..Default::default()
        },
        45, // ~10.5m along -Z -> well under the overhang [-14, -4]
    );
    let inside_cave = *app.world().get::<CharacterState>(cave_walker).unwrap();
    assert!(
        inside_cave.grounded,
        "player should walk cleanly on trimesh cave floor"
    );
    assert!(
        inside_cave.position.z < -6.0 && inside_cave.position.z > -13.0,
        "expected player inside cave under overhang, got {:?}",
        inside_cave.position
    );
    assert!(
        (inside_cave.position.y - CHARACTER_HALF_HEIGHT).abs() < 0.1,
        "player feet should stay on y=0 cave floor, got y={}",
        inside_cave.position.y
    );

    // 2. Jump inside the cave -> overhang ceiling at y=2.6 must cap player head cleanly below 2.6m!
    let mut peak_y = inside_cave.position.y;
    step_ticks(
        &mut app,
        cave_walker,
        InputCommand {
            jump: true,
            ..Default::default()
        },
        1,
    );
    for _ in 0..18 {
        step_ticks(&mut app, cave_walker, InputCommand::default(), 1);
        let y = app
            .world()
            .get::<CharacterState>(cave_walker)
            .unwrap()
            .position
            .y;
        peak_y = peak_y.max(y);
    }
    let head_peak_y = peak_y + CHARACTER_HALF_HEIGHT;
    assert!(
        head_peak_y <= 2.65,
        "cave ceiling at y=2.6 should block upward jump (head reached y={head_peak_y:.2})"
    );

    // 3. Simultaneously spawn a second character ON TOP of the cave roof (y = 3.2) directly above
    // the first character — true multi-level 3D geometry impossible with a single heightfield!
    let roof_start = CharacterState::standing_at(0.0, 3.2, -9.0, 0.0);
    let roof_walker = app
        .world_mut()
        .spawn((
            NetEntityId(EntityId(2)),
            roof_start,
            PendingInput::default(),
            Transform::from_translation(roof_start.position),
        ))
        .id();
    step_ticks(
        &mut app,
        roof_walker,
        InputCommand {
            move_right: 1.0,
            ..Default::default()
        },
        15,
    );
    let on_roof = *app.world().get::<CharacterState>(roof_walker).unwrap();
    assert!(
        on_roof.grounded,
        "player should walk cleanly on top of cave roof"
    );
    assert!(
        (on_roof.position.y - (3.2 + CHARACTER_HALF_HEIGHT)).abs() < 0.1,
        "rooftop walker should remain at y=3.2 + half_height, got y={}",
        on_roof.position.y
    );

    // 4. Verify skillshot projectile collides with the trimesh cave overhang ceiling.
    #[derive(Resource, Default)]
    struct CeilingHit(bool);
    app.init_resource::<CeilingHit>();
    app.add_systems(Update, |sq: SpatialQuery, mut out: ResMut<CeilingHit>| {
        let filter = world_static_filter();
        let outcome = step_projectile_segment(
            Vec3::new(0.0, 2.2, -9.0),
            Vec3::new(0.0, 24.0, 0.0), // aimed straight up into y=2.6 ceiling
            SIM_DT,
            0.25,
            EntityId(1),
            Faction::Player,
            &[],
            &sq,
            &filter,
        );
        out.0 = matches!(outcome, ProjectileStepOutcome::HitWorld(_));
    });
    app.update();
    assert!(
        app.world().resource::<CeilingHit>().0,
        "projectile fired upward inside cave must collide with trimesh ceiling"
    );
}

fn collect_col_glbs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_col_glbs(&path, out);
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.ends_with(".col.glb")
        {
            out.push(path);
        }
    }
}

#[test]
fn all_committed_col_glb_assets_validate_cleanly() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let assets_dir = workspace_root.join("assets");
    let mut files = Vec::new();
    collect_col_glbs(&assets_dir, &mut files);

    for path in files {
        let mesh = load_glb_collision_mesh(&path)
            .unwrap_or_else(|err| panic!("invalid collision mesh {}: {err}", path.display()));
        assert!(
            mesh.triangle_count() > 0,
            "collision mesh {} must contain at least one triangle",
            path.display()
        );
    }
}

#[test]
fn player_can_walk_from_plaza_into_real_north_cave_under_ceiling() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoSimPlugin {
            world_seed: DEFAULT_WORLD_SEED,
        },
    ));
    let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
    app.finish();
    app.cleanup();
    app.update();
    app.update();

    // Start just north of the central pillar (x = 0, z = -14) facing -Z straight into the North Cave.
    let start = CharacterState::standing_at(0.0, 0.0, -14.0, 0.0);
    let entity = app
        .world_mut()
        .spawn((
            NetEntityId(EntityId(1)),
            start,
            PendingInput::default(),
            Transform::from_translation(start.position),
        ))
        .id();

    step_ticks(
        &mut app,
        entity,
        InputCommand {
            move_forward: 1.0,
            yaw: 0.0,
            ..Default::default()
        },
        60, // ~14m north -> deep inside the cave chamber around z = -28
    );

    let inside = *app.world().get::<CharacterState>(entity).unwrap();
    assert!(
        inside.grounded,
        "player should remain grounded walking into the real North Cave"
    );
    assert!(
        inside.position.z < -25.0 && inside.position.z > -37.0,
        "expected player inside North Cave chamber, got {:?}",
        inside.position
    );

    // Verify overhead cave ceiling is detected above the player inside the real cave.
    #[derive(Resource, Default)]
    struct OverheadHit(Option<f32>);
    app.init_resource::<OverheadHit>();
    let player_pos = inside.position;
    app.add_systems(
        Update,
        move |sq: SpatialQuery, mut out: ResMut<OverheadHit>| {
            let filter = world_static_filter();
            let head = player_pos + Vec3::Y * 0.9;
            out.0 = sq
                .cast_ray(head, Dir3::Y, 8.0, true, &filter)
                .map(|h| head.y + h.distance);
        },
    );
    app.update();

    let ceiling_y = app.world().resource::<OverheadHit>().0;
    assert!(
        ceiling_y.is_some_and(|y| y > 2.5 && y < 7.0),
        "expected real North Cave ceiling overhead inside chamber, got {ceiling_y:?}"
    );
}

#[test]
fn indoor_cursor_aim_and_ground_reticle_never_snap_to_cave_roof() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins.set(ScheduleRunnerPlugin::run_once()),
        MmoSimPlugin {
            world_seed: DEFAULT_WORLD_SEED,
        },
    ));
    let fixed_step = app.world().resource::<Time<Fixed>>().timestep();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(fixed_step));
    app.finish();
    app.cleanup();
    app.update();
    app.update();

    #[derive(Resource, Default)]
    struct AimErrors(Vec<String>);
    app.init_resource::<AimErrors>();

    app.add_systems(Update, |sq: SpatialQuery, mut errs: ResMut<AimErrors>| {
        let filter = world_static_filter();
        let player_pos = Vec3::new(0.0, CHARACTER_HALF_HEIGHT, -27.0);
        let head = player_pos + Vec3::Y * 0.9;
        let ceiling_y = sq
            .cast_ray(head, Dir3::Y, 8.0, true, &filter)
            .map(|h| head.y + h.distance)
            .expect("overhead cave ceiling at (0, -27)");
        let cutaway_y = Some((player_pos.y + 1.1).min(ceiling_y - 0.15));

        let lurker_id = EntityId(42);
        let lurker_pos = Vec3::new(0.0, 0.15 + CHARACTER_HALF_HEIGHT, -30.0);
        let roof_dummy_id = EntityId(99);
        let roof_dummy_pos = Vec3::new(0.0, 5.8 + CHARACTER_HALF_HEIGHT, -29.0);
        let targets = [
            UnitHitbox {
                entity_id: lurker_id,
                position: lurker_pos,
                faction: Faction::HostileNpc,
                alive: true,
            },
            UnitHitbox {
                entity_id: roof_dummy_id,
                position: roof_dummy_pos,
                faction: Faction::HostileNpc,
                alive: true,
            },
        ];

        // Sweep 8 camera orbit azimuths around the real 49-degree high-angle camera.
        let cam_pitch = 0.85_f32;
        let cam_dist = 15.0_f32;
        let cam_focus = player_pos + Vec3::Y * 0.6;

        let floor_targets = [
            Vec3::new(0.0, 0.05, -25.0),
            Vec3::new(-2.2, 0.05, -28.0),
            Vec3::new(2.2, 0.05, -28.0),
            Vec3::new(0.0, 0.05, -31.5),
            Vec3::new(-2.0, 0.05, -33.0),
            Vec3::new(2.0, 0.05, -33.0),
        ];

        for deg in (0..360).step_by(45) {
            let yaw = (deg as f32).to_radians();
            let offset = Quat::from_rotation_y(yaw)
                * Quat::from_rotation_x(-cam_pitch)
                * Vec3::new(0.0, 0.0, cam_dist);
            let cam_pos = cam_focus + offset;

            // 1. Every floor point inside the chamber must land on the cave floor, NEVER on the roof.
            for &target in &floor_targets {
                let dir = Dir3::new(target - cam_pos).unwrap();
                let hit = raycast_crosshair_aim(
                    cam_pos,
                    dir,
                    80.0,
                    cutaway_y,
                    Some(EntityId(1)),
                    &targets,
                    &sq,
                    &filter,
                );
                let clamped =
                    clamp_ground_aim_point(player_pos, hit.ground_point, 24.0, &sq, &filter);

                if hit.ground_point.y > 2.0 {
                    errs.0.push(format!(
                        "yaw={deg} target={target:?}: ray hit overhead roof at {:?}",
                        hit.ground_point
                    ));
                }
                if clamped.y > 1.0 {
                    errs.0.push(format!(
                        "yaw={deg} target={target:?}: 3D reticle snapped above floor at {clamped:?}"
                    ));
                }
            }

            // 2. Aiming at Cave Lurker inside the chamber must hover Cave Lurker from every angle.
            let to_lurker = Dir3::new(lurker_pos - cam_pos).unwrap();
            let hit = raycast_crosshair_aim(
                cam_pos,
                to_lurker,
                80.0,
                cutaway_y,
                Some(EntityId(1)),
                &targets,
                &sq,
                &filter,
            );
            if hit.hovered_unit != Some(lurker_id) {
                errs.0.push(format!(
                    "yaw={deg}: expected to hover Cave Lurker, got {:?} (ground={:?})",
                    hit.hovered_unit, hit.ground_point
                ));
            }
        }

        // 3. Clamping a point near an interior wall (y = 1.8) must snap down to the cave floor, not up to roof.
        let wall_clamped =
            clamp_ground_aim_point(player_pos, Vec3::new(0.0, 1.8, -30.0), 24.0, &sq, &filter);
        if wall_clamped.y > 0.6 {
            errs.0.push(format!(
                "wall clamp snapped upward onto roof: {wall_clamped:?}"
            ));
        }

        // 4. Standing ON TOP of the cave roof must keep ground clamping on the rooftop (not drop into cave).
        let rooftop_player = Vec3::new(0.0, 5.5 + CHARACTER_HALF_HEIGHT, -29.0);
        let rooftop_clamped = clamp_ground_aim_point(
            rooftop_player,
            Vec3::new(0.0, 5.5, -29.0),
            24.0,
            &sq,
            &filter,
        );
        if rooftop_clamped.y < 3.0 {
            errs.0.push(format!(
                "rooftop clamp dropped through roof into cave: {rooftop_clamped:?}"
            ));
        }

        // 5. Line of sight between Cave Lurker inside the cave and a player on top of the cave roof
        // must be blocked by the cave roof, while LoS inside the cave chamber must be clear.
        if has_line_of_sight(lurker_pos, rooftop_player, &sq, &filter) {
            errs.0
                .push("has_line_of_sight must be blocked through the solid cave roof".to_string());
        }
        if !has_line_of_sight(lurker_pos, player_pos, &sq, &filter) {
            errs.0
                .push("has_line_of_sight must be clear inside the open cave chamber".to_string());
        }
    });

    app.update();
    let errors = &app.world().resource::<AimErrors>().0;
    assert!(
        errors.is_empty(),
        "indoor aiming failures:\n{}",
        errors.join("\n")
    );
}
