import bevy_pbr::render::{
    forward_io::{FragmentOutput, VertexOutput},
    mesh_view_bindings::view,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
    pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT,
};

struct OcclusionCutoutUniform {
    // xyz = local player chest world position, w = local player feet world Y
    player_chest_and_feet: vec4<f32>,
    // x = inner_radius (m), y = outer_radius (m), z = min_opacity (0..1), w = cutout_strength (0..1)
    params: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100)
var<storage, read> cutout: OcclusionCutoutUniform;

/// Interleaved Gradient Noise (Jimenez 2014) for fine, grid-free screen-space dithering.
fn interleaved_gradient_noise(screen_pos: vec2<f32>) -> f32 {
    let magic = vec3<f32>(0.06711056, 0.00583715, 52.9829189);
    return fract(magic.z * fract(dot(floor(screen_pos), magic.xy)));
}

/// Discards pixels inside a depth-guarded circular window around the Camera -> Player sightline
/// to create a semi-transparent cutout on the opaque pipeline (zero sorting bugs, shadows intact).
fn apply_occlusion_cutout(frag_pos: vec3<f32>, screen_pos: vec2<f32>) {
    let strength = cutout.params.w;
    if strength <= 0.001 {
        return;
    }

    let player_chest = cutout.player_chest_and_feet.xyz;
    let player_feet_y = cutout.player_chest_and_feet.w;

    // Never cut away floors, terrain, or stairs underneath the player's feet.
    if frag_pos.y <= player_feet_y + 0.15 {
        return;
    }

    let cam_pos = view.world_position;
    let cam_to_player = player_chest - cam_pos;
    let ray_len = length(cam_to_player);
    if ray_len <= 0.5 {
        return;
    }
    let ray_dir = cam_to_player / ray_len;

    let cam_to_frag = frag_pos - cam_pos;
    let along = dot(cam_to_frag, ray_dir);

    // Only cut surfaces strictly between the camera and the player (never walls behind the player).
    if along <= 0.25 || along >= ray_len - 0.35 {
        return;
    }

    let closest_on_ray = cam_pos + ray_dir * along;
    let perp_dist = length(frag_pos - closest_on_ray);

    // Perspective-scale the radius along the sightline so the circular window keeps a consistent
    // screen-space size around the player even on closer foreground walls.
    let depth_scale = clamp(along / ray_len, 0.55, 1.0);
    let inner_r = cutout.params.x * depth_scale;
    let outer_r = cutout.params.y * depth_scale;

    if perp_dist >= outer_r {
        return;
    }

    let radial_t = smoothstep(inner_r, outer_r, perp_dist);
    let target_opacity = mix(cutout.params.z, 1.0, radial_t);
    let opacity = mix(1.0, target_opacity, strength);

    if interleaved_gradient_noise(screen_pos) >= opacity {
        discard;
    }
}

@fragment
fn fragment(
    vertex_output: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    let in = vertex_output;

    apply_occlusion_cutout(in.world_position.xyz, in.position.xy);

    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );

    var out: FragmentOutput;
    if (pbr_input.material.flags & STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        out.color = apply_pbr_lighting(pbr_input);
    } else {
        out.color = pbr_input.material.base_color;
    }

    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
