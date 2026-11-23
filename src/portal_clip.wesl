// Room geometry: the standard PBR fragment shader, but only drawn inside the
// on-screen window through which its room (or corridor) is seen (see
// `cull_rooms` in world.rs). Each mesh's `MeshTag` picks its cell's window in
// `windows`: per slot, a header (x = number of edges) and then up to
// `MAX_EDGES` edges (a, b, c), inside where a*x + b*y + c >= 0 for the
// fragment's NDC position (x, y). Slot 0 is never clipped.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_functions::get_tag,
    mesh_view_bindings::view,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<storage, read> windows: array<vec4<f32>>;

// Must match `SLOT_STRIDE` in world.rs.
const SLOT_STRIDE: u32 = 12u;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    let slot = get_tag(in.instance_index);
    if slot != 0u {
        let base = slot * SLOT_STRIDE;
        let count = min(u32(windows[base].x), SLOT_STRIDE - 1u);
        let vp = view.viewport;
        let ndc = vec2(
            (in.position.x - vp.x) / vp.z * 2.0 - 1.0,
            1.0 - (in.position.y - vp.y) / vp.w * 2.0,
        );
        // Edges are normalised, so this is a distance in NDC: 1.5 pixels of
        // slack, so neighbouring cells meet without a seam.
        let slack = 3.0 / vp.w;
        for (var i = 0u; i < count; i++) {
            let e = windows[base + 1u + i];
            if dot(e.xy, ndc) + e.z < -slack {
                discard;
            }
        }
    }

    var pbr_input = pbr_input_from_standard_material(in, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );
    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
