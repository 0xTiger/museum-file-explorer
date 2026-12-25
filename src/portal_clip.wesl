// Room geometry: the standard PBR fragment shader, but only drawn inside the
// on-screen window through which its room (or corridor) is seen (see
// `cull_rooms` in world.rs), and lit by its own room's lamps and fire rather
// than by light entities, so light doesn't pass through walls into other
// rooms. Each mesh's `MeshTag` picks its cell's slot in `windows`:
//
// - a header (x = number of edges) and then up to `MAX_EDGES` edges
//   (a, b, c), inside where a*x + b*y + c >= 0 for the fragment's NDC
//   position (x, y);
// - two rows of lamps, each as (first lamp, count) and (step to the next,
//   one more than the number of the lamp that blinks, or 0);
// - a fire, as (position, flicker phase) and (x = whether there is one);
// - two rings of lights, each as (centre on the floor, count), (radius,
//   height, angle of the first light from +x towards +z, whether they are
//   spotlights) and, for spotlights, (height above the centre they are
//   aimed at, cosine of the angle from their axis where their light ends,
//   cosine of that where it is full, brightness).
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
const SLOT_STRIDE: u32 = LIGHTS_AT + 12u;
// Most lights of a ring that are gone through.
const MAX_RING: i32 = 16;

const PI: f32 = 3.14159265;
// Luminous intensity (lumens / 4 pi) times linear colour, and range.
const LAMP_COLOR: vec3<f32> = vec3(55704.0, 38650.0, 21170.0);
const LAMP_RANGE: f32 = 16.0;
const FIRE_COLOR: vec3<f32> = vec3(17507.0, 4592.0, 580.0);
const FIRE_RANGE: f32 = 9.0;
// A spotlight's colour, to be multiplied by its brightness, and its range.
const SPOT_COLOR: vec3<f32> = vec3(1.0, 0.92, 0.78);
const SPOT_RANGE: f32 = 80.0;

// Vertex alpha of the boxes a glint sweeps across (they are opaque all the
// same). Must match `GLINT_ALPHA` in layout.rs.
const GLINT_ALPHA: f32 = 0.5;
// The glint: bands of light `GLINT_WIDTH` across and `GLINT_GAP` apart (m),
// lying diagonally to the floor's grid and crossing it at `GLINT_SPEED`.
const GLINT_WIDTH: f32 = 0.07;
const GLINT_GAP: f32 = 4.0;
const GLINT_SPEED: f32 = 1.6;
const GLINT_COLOR: vec3<f32> = vec3(2.2, 2.0, 1.5);

// How bright the glint is at `p` right now, from 0 to 1.
fn glint(p: vec3<f32>) -> f32 {
    let along = (p.x + p.z) * 0.70710678 + globals.time * GLINT_SPEED;
    let d = (fract(along / GLINT_GAP) - 0.5) * GLINT_GAP;
    return exp(-d * d / (GLINT_WIDTH * GLINT_WIDTH));
}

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

// Whether the failing lamp at `at` is on right now (1) or off (0): a few
// incommensurate sines make it stutter irregularly, mostly on.
fn blink_on(at: vec3<f32>) -> f32 {
    let t = globals.time + at.x * 0.37 + at.z * 0.53;
    return step(-0.4, sin(t * 2.1) + 0.7 * sin(t * 5.3 + 1.3) + 0.5 * sin(t * 11.9 + 0.4));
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
    let blinking = i32(windows[row + 1u].w) - 1;
    let nearest = i32(round(dot(p - first.xyz, stride) / max(dot(stride, stride), 0.0001)));
    var light = vec3(0.0);
    for (var i = max(nearest - 2, 0); i <= min(nearest + 2, count - 1); i++) {
        let at = first.xyz + stride * f32(i);
        var color = LAMP_COLOR;
        if i == blinking {
            color *= blink_on(at);
        }
        light += point_light(p, n, at, color, LAMP_RANGE);
    }
    return light;
}

// Light from the ring of lights at `row`.
fn ring_light(p: vec3<f32>, n: vec3<f32>, row: u32) -> vec3<f32> {
    let centre = windows[row];
    let count = min(i32(centre.w), MAX_RING);
    if count <= 0 {
        return vec3(0.0);
    }
    let shape = windows[row + 1u];
    let spot = windows[row + 2u];
    var light = vec3(0.0);
    for (var i = 0; i < count; i++) {
        let angle = shape.z + f32(i) * 2.0 * PI / f32(count);
        let at = centre.xyz + vec3(shape.x * cos(angle), shape.y, shape.x * sin(angle));
        if shape.w > 0.0 {
            // Only what is within the cone about its axis.
            let axis = normalize(centre.xyz + vec3(0.0, spot.x, 0.0) - at);
            let cone = smoothstep(spot.y, spot.z, dot(normalize(p - at), axis));
            light += point_light(p, n, at, SPOT_COLOR * spot.w, SPOT_RANGE) * cone;
        } else {
            light += point_light(p, n, at, LAMP_COLOR, LAMP_RANGE);
        }
    }
    return light;
}

// Light from all the lights of the cell in `slot`.
fn cell_light(p: vec3<f32>, n: vec3<f32>, slot: u32) -> vec3<f32> {
    if slot == 0u {
        return vec3(0.0);
    }
    let base = slot * SLOT_STRIDE + LIGHTS_AT;
    var light = lamp_row(p, n, base) + lamp_row(p, n, base + 2u)
        + ring_light(p, n, base + 6u) + ring_light(p, n, base + 9u);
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
    // Only vertex colours give an opaque material this alpha.
    let glints = abs(pbr_input.material.base_color.a - GLINT_ALPHA) < 0.02;
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );
    // The fitting of a blinking lamp goes dark with its light: whatever
    // glows right above the light is that.
    if slot != 0u {
        let row = slot * SLOT_STRIDE + LIGHTS_AT;
        let blinking = i32(windows[row + 1u].w) - 1;
        if blinking >= 0 {
            let at = windows[row].xyz + windows[row + 1u].xyz * f32(blinking);
            let off = pbr_input.world_position.xyz - at;
            if dot(off, off) < 0.5 && off.y > 0.0 {
                let dim = mix(0.04, 1.0, blink_on(at));
                pbr_input.material.emissive = vec4(pbr_input.material.emissive.rgb * dim, pbr_input.material.emissive.a);
            }
        }
    }
    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    let light = cell_light(pbr_input.world_position.xyz, pbr_input.N, slot);
    out.color = vec4(
        out.color.rgb + view.exposure * pbr_input.material.base_color.rgb / PI * light,
        out.color.a,
    );
    if glints {
        out.color = vec4(out.color.rgb + GLINT_COLOR * glint(pbr_input.world_position.xyz), out.color.a);
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
