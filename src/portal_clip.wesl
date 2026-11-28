// Room geometry: the standard PBR fragment shader, but only drawn inside the
// on-screen window through which its room (or corridor) is seen (see
// `cull_rooms` in world.rs), and lit by its own room's lamps and fire rather
// than by light entities, so light doesn't pass through walls into other
// rooms. Each mesh's `MeshTag` picks its cell's slot in `windows`:
//
// - a header (x = number of edges) and then up to `MAX_EDGES` edges
//   (a, b, c), inside where a*x + b*y + c >= 0 for the fragment's NDC
//   position (x, y);
// - two rows of lamps, each as (first lamp, count) and (step to the next);
// - a fire, as (position, flicker phase) and (x = whether there is one).
//
// Slot 0 is never clipped, and has no lights.

import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_functions::get_tag,
    mesh_view_bindings::view,
    mesh_view_bindings::globals,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
};

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<storage, read> windows: array<vec4<f32>>;

// Must match `MAX_EDGES`, `LIGHT_ROWS` and `SLOT_STRIDE` in world.rs.
const MAX_EDGES: u32 = 11u;
const LIGHTS_AT: u32 = MAX_EDGES + 1u;
const SLOT_STRIDE: u32 = LIGHTS_AT + 6u;

const PI: f32 = 3.14159265;
// Luminous intensity (lumens / 4 pi) times linear colour, and range.
const LAMP_COLOR: vec3<f32> = vec3(55704.0, 38650.0, 21170.0);
const LAMP_RANGE: f32 = 16.0;
const FIRE_COLOR: vec3<f32> = vec3(17507.0, 4592.0, 580.0);
const FIRE_RANGE: f32 = 9.0;

// Diffuse light arriving at `p` (with normal `n`) from a point light, with
// the same falloff as Bevy's point lights.
fn point_light(p: vec3<f32>, n: vec3<f32>, at: vec3<f32>, color: vec3<f32>, range: f32) -> vec3<f32> {
    let to = at - p;
    let d2 = dot(to, to);
    let f = d2 / (range * range);
    let falloff = saturate(1.0 - f * f);
    let attenuation = falloff * falloff / max(d2, 0.0001);
    return color * (attenuation * max(dot(n, to * inverseSqrt(max(d2, 0.0001))), 0.0));
}

// Light from the row of lamps at `row`. Only the lamps around the nearest
// one are in range: they are at least `LAMP_RANGE` / 2.5 apart.
fn lamp_row(p: vec3<f32>, n: vec3<f32>, row: u32) -> vec3<f32> {
    let first = windows[row];
    let stride = windows[row + 1u].xyz;
    let count = i32(first.w);
    if count <= 0 {
        return vec3(0.0);
    }
    let nearest = i32(round(dot(p - first.xyz, stride) / max(dot(stride, stride), 0.0001)));
    var light = vec3(0.0);
    for (var i = max(nearest - 2, 0); i <= min(nearest + 2, count - 1); i++) {
        light += point_light(p, n, first.xyz + stride * f32(i), LAMP_COLOR, LAMP_RANGE);
    }
    return light;
}

// Light from all the lights of the cell in `slot`.
fn cell_light(p: vec3<f32>, n: vec3<f32>, slot: u32) -> vec3<f32> {
    if slot == 0u {
        return vec3(0.0);
    }
    let base = slot * SLOT_STRIDE + LIGHTS_AT;
    var light = lamp_row(p, n, base) + lamp_row(p, n, base + 2u);
    if windows[base + 5u].x > 0.0 {
        let fire = windows[base + 4u];
        // A few incommensurate sines read as an irregular flicker.
        let t = globals.time + fire.w;
        let flicker = 0.8
            + 0.1 * sin(t * 7.3)
            + 0.06 * sin(t * 13.1 + 1.7)
            + 0.04 * sin(t * 23.7 + 0.4);
        light += point_light(p, n, fire.xyz, FIRE_COLOR * flicker, FIRE_RANGE);
    }
    return light;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    let slot = get_tag(in.instance_index);
    if slot != 0u {
        let base = slot * SLOT_STRIDE;
        let count = min(u32(windows[base].x), MAX_EDGES);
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
    let light = cell_light(pbr_input.world_position.xyz, pbr_input.N, slot);
    out.color = vec4(
        out.color.rgb + view.exposure * pbr_input.material.base_color.rgb / PI * light,
        out.color.a,
    );
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
