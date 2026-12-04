// Screen-space global illumination: light bouncing off what's on screen onto what's near it.
// At a fraction of the resolution, each pixel casts a few rays over its hemisphere through
// the depth buffer; what a ray hits first gives its colour (the lit scene) back. Two
// depth- and normal-aware blurs smooth it, an optional temporal pass accumulates it over
// frames, and the composition brings it back up by depth and normal and adds it to the lit
// image, before the sky and transparent surfaces.

struct GiParams {
    // xy: the low resolution's size, zw: 1 / it.
    low: vec4<f32>,
    // xy: the full size, zw: 1 / it.
    full: vec4<f32>,
    // x: ray length, y: thickness, z: normal bias, w: intensity × diffuse reflectance.
    trace: vec4<f32>,
    // x: radiance clamp, y: max receiving distance, z: refine hits, w: hit rejection.
    limits: vec4<f32>,
    // x: rays, y: steps, z: pattern phase, w: spatial tap spacing.
    budget: vec4<f32>,
    // x: temporal weight, y: ambient removal, z: ambient reflectance, w: shadows kept.
    misc: vec4<f32>,
    prev_view_proj: mat4x4<f32>,
    prev_view: mat4x4<f32>,
};

@group(1) @binding(0) var<uniform> gp: GiParams;
@group(1) @binding(1) var depth_tex: texture_depth_2d;
// View-space normals (zero where nothing opaque is).
@group(1) @binding(2) var normal_tex: texture_2d<f32>;
// Tracing: the lit scene. Filters and composition: the GI so far (rgb, eye depth in a).
@group(1) @binding(3) var src_tex: texture_2d<f32>;
// Temporal: last frame's GI. Ambient composition: the lit scene.
@group(1) @binding(4) var other_tex: texture_2d<f32>;

const TWO_PI: f32 = 6.28318530718;

fn full_px(uv: vec2<f32>) -> vec2<i32> {
    return clamp(vec2<i32>(uv * gp.full.xy), vec2<i32>(0), vec2<i32>(gp.full.xy) - 1);
}

fn raw_depth(uv: vec2<f32>) -> f32 {
    return textureLoad(depth_tex, full_px(uv), 0);
}

fn is_sky(raw: f32) -> bool {
    return raw >= 0.999999;
}

// In the view's space, then placed by the view (as `world_from_depth`: precise far from the
// world's origin).
fn world_at(uv: vec2<f32>, raw: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, raw, 1.0);
    let v = frame.inv_proj * ndc;
    return (frame.inv_view * vec4<f32>(v.xyz / v.w, 1.0)).xyz;
}

fn eye_depth_of(p: vec3<f32>) -> f32 {
    return -(frame.view * vec4<f32>(p, 1.0)).z;
}

fn eye_depth(uv: vec2<f32>, raw: f32) -> f32 {
    return eye_depth_of(world_at(uv, raw));
}

// The world normal at `uv` (zero where none was drawn).
fn normal_at(uv: vec2<f32>) -> vec3<f32> {
    let v = textureLoad(normal_tex, full_px(uv), 0).xyz;
    if (dot(v, v) < 0.25) {
        return vec3<f32>(0.0);
    }
    return normalize((frame.inv_view * vec4<f32>(normalize(v), 0.0)).xyz);
}

// Where `p` is on screen (uv from the top left), and whether it's in front of the camera.
fn screen_of(p: vec3<f32>) -> vec3<f32> {
    let c = frame.view_proj * vec4<f32>(p, 1.0);
    if (c.w <= 1e-6) {
        return vec3<f32>(-1.0, -1.0, 0.0);
    }
    let n = c.xy / c.w;
    return vec3<f32>(n.x * 0.5 + 0.5, 0.5 - n.y * 0.5, 1.0);
}

fn outside(uv: vec2<f32>) -> bool {
    return any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0));
}

// The centre of the low-resolution pixel `uv` is in.
fn low_uv(uv: vec2<f32>) -> vec2<f32> {
    return (clamp(floor(uv * gp.low.xy), vec2<f32>(0.0), gp.low.xy - 1.0) + 0.5) * gp.low.zw;
}

fn load_at(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(t));
    return textureLoad(t, clamp(vec2<i32>(uv * vec2<f32>(size)), vec2<i32>(0), size - 1), 0);
}

// What the scene's ambient light gives a surface facing `n` (as the opaque pass lights it).
fn ambient_light(n: vec3<f32>) -> vec3<f32> {
    let mode = u32(frame.ambient.x);
    var c: vec3<f32>;
    if (mode == 0u) {
        c = textureSampleLevel(irradiance_map, linear_clamp, n, 0.0).rgb;
    } else if (mode == 1u) {
        if (n.y >= 0.0) {
            c = mix(frame.gradient_horizon.rgb, frame.gradient_top.rgb, n.y);
        } else {
            c = mix(frame.gradient_horizon.rgb, frame.gradient_bottom.rgb, -n.y);
        }
    } else {
        c = frame.ambient_color.rgb;
    }
    return max(c * frame.ambient.y, vec3<f32>(0.0));
}

fn ambient_estimate(n: vec3<f32>) -> vec3<f32> {
    return ambient_light(n) * gp.misc.z * gp.misc.y;
}

// How much a neighbour counts when smoothing or upsampling: close in depth, alike in normal.
fn geometry_weight(center_depth: f32, tap_depth: f32, n: vec3<f32>, tap_uv: vec2<f32>) -> f32 {
    let dw = saturate(1.0 - abs(center_depth - tap_depth) / max(0.02, center_depth * 0.015));
    var nw = saturate(dot(n, normal_at(tap_uv)));
    nw = nw * nw;
    return dw * nw * nw * step(0.00001, tap_depth);
}

struct FsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_gi(@builtin(vertex_index) i: u32) -> FsOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: FsOut;
    o.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    o.uv = uv;
    return o;
}

// Rays over each low-resolution pixel's hemisphere: the light they find (rgb) and the
// pixel's eye depth (a; 0 for the sky).
@fragment
fn fs_trace(in: FsOut) -> @location(0) vec4<f32> {
    let uv = low_uv(in.uv);
    let raw = raw_depth(uv);
    if (is_sky(raw)) {
        return vec4<f32>(0.0);
    }
    let receiver = world_at(uv, raw);
    let depth = eye_depth_of(receiver);
    if (depth >= gp.limits.y) {
        return vec4<f32>(0.0, 0.0, 0.0, min(depth, 60000.0));
    }
    let n = normal_at(uv);
    if (dot(n, n) < 0.25) {
        return vec4<f32>(0.0, 0.0, 0.0, min(depth, 60000.0));
    }
    let radius = gp.trace.x;
    let thickness = gp.trace.y;
    let bias = gp.trace.z;
    let origin = receiver + n * bias;
    var axis = vec3<f32>(0.0, 1.0, 0.0);
    if (abs(n.z) < 0.999) {
        axis = vec3<f32>(0.0, 0.0, 1.0);
    }
    let tangent = normalize(cross(axis, n));
    let bitangent = cross(n, tangent);
    let cell = floor(uv * gp.low.xy);
    let noise = fract(52.9829189 * fract(dot(cell, vec2<f32>(0.06711056, 0.00583715))) + gp.budget.z);
    let rays = i32(gp.budget.x);
    let steps = i32(gp.budget.y);
    let near = frame.planes.x;
    var radiance = vec3<f32>(0.0);
    for (var ray = 0; ray < rays; ray = ray + 1) {
        let u = (f32(ray) + 0.5) / f32(rays);
        let angle = TWO_PI * fract(noise + f32(ray) * 0.618033989);
        let dir = tangent * (sqrt(u) * cos(angle)) + bitangent * (sqrt(u) * sin(angle)) + n * sqrt(1.0 - u);
        var previous = 0.0;
        for (var i = 0; i < steps; i = i + 1) {
            var t = (f32(i) + 0.75 + noise * 0.25) / f32(steps);
            var along = radius * t * t;
            let p = origin + dir * along;
            let ray_depth = eye_depth_of(p);
            if (ray_depth <= near) {
                break;
            }
            let s = screen_of(p);
            var hit_uv = s.xy;
            if (s.z < 0.5 || outside(hit_uv)) {
                break;
            }
            var scene_raw = raw_depth(hit_uv);
            if (is_sky(scene_raw)) {
                previous = along;
                continue;
            }
            var delta = ray_depth - eye_depth(hit_uv, scene_raw);
            if (delta < 0.0) {
                previous = along;
                continue;
            }
            // The first crossing, narrowed down by two more depth checks.
            if (gp.limits.z > 0.5) {
                var lo = previous;
                var hi = along;
                for (var r = 0; r < 2; r = r + 1) {
                    let mid = (lo + hi) * 0.5;
                    let mp = origin + dir * mid;
                    let ms = screen_of(mp);
                    if (ms.z < 0.5 || outside(ms.xy)) {
                        break;
                    }
                    let mid_raw = raw_depth(ms.xy);
                    let mid_delta = eye_depth_of(mp) - eye_depth(ms.xy, mid_raw);
                    if (!is_sky(mid_raw) && mid_delta >= 0.0) {
                        hi = mid;
                        hit_uv = ms.xy;
                        scene_raw = mid_raw;
                        delta = mid_delta;
                    } else {
                        lo = mid;
                    }
                }
                along = hi;
                t = sqrt(hi / radius);
            }
            // The first thing in the way ends the ray, thick enough or not: no light through walls.
            if (delta <= thickness && along > bias * 2.0) {
                let hit_n = normal_at(hit_uv);
                let facing = saturate(dot(hit_n, -dir) * 4.0);
                var confidence = 1.0;
                if (gp.limits.w > 0.0) {
                    let hit_p = world_at(hit_uv, scene_raw);
                    let to_hit = hit_p - origin;
                    let on_ray = dot(to_hit, dir);
                    let off_ray = length(to_hit - dir * on_ray);
                    var footprint = 2.0 * gp.full.w / max(abs(frame.proj[1][1]), 0.0001);
                    if (frame.eye.w < 0.5) {
                        footprint = footprint * eye_depth_of(hit_p);
                    }
                    let tolerance = max(0.01, min(thickness * 0.25, 0.1) + footprint * 1.5);
                    var geometry = saturate(1.0 - off_ray / tolerance);
                    // Crossing a depth slab isn't enough: the surface must face the receiver.
                    let actual = to_hit * inverseSqrt(max(dot(to_hit, to_hit), 0.000001));
                    geometry = geometry * smoothstep(0.0, 0.15, dot(n, actual));
                    geometry = geometry * smoothstep(0.0, 0.15, dot(hit_n, -actual));
                    var to_camera = normalize(frame.eye.xyz - hit_p);
                    if (frame.eye.w > 0.5) {
                        to_camera = -frame.forward.xyz;
                    }
                    geometry = geometry * smoothstep(0.05, 0.25, dot(hit_n, to_camera));
                    geometry = geometry * step(bias, on_ray) * step(on_ray, radius);
                    confidence = mix(1.0, geometry, gp.limits.w);
                }
                let edge = min(hit_uv, 1.0 - hit_uv);
                let fade = saturate(min(edge.x, edge.y) * 20.0) * (1.0 - t * t);
                // Point sampled, as the depth was: no colour borrowed across silhouettes.
                var color = max(load_at(src_tex, hit_uv).rgb, vec3<f32>(0.0));
                if (gp.misc.y > 0.0) {
                    color = max(color - ambient_estimate(hit_n), vec3<f32>(0.0));
                }
                // Bright samples clamped without changing their colour.
                color = color * min(1.0, gp.limits.x / max(dot(color, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0001));
                radiance = radiance + color * facing * fade * confidence;
            }
            break;
        }
    }
    let distance_fade = saturate((gp.limits.y - depth) / max(1.0, gp.limits.y * 0.2));
    return vec4<f32>(radiance * (distance_fade / f32(rays)), min(depth, 60000.0));
}

fn blur(uv_in: vec2<f32>, axis: vec2<f32>) -> vec4<f32> {
    let uv = low_uv(uv_in);
    let center = load_at(src_tex, uv);
    if (center.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    let n = normal_at(uv);
    var sum = center.rgb;
    var weights = 1.0;
    for (var o = -2; o <= 2; o = o + 1) {
        if (o == 0) {
            continue;
        }
        // The distance rounded before its sign: fractional spacings stay symmetric.
        let off = sign(f32(o)) * floor(abs(f32(o)) * gp.budget.w + 0.5);
        let tap_uv = low_uv(uv + axis * off * gp.low.zw);
        let tap = load_at(src_tex, tap_uv);
        var w = 0.375;
        if (abs(o) == 1) {
            w = 0.75;
        }
        w = w * geometry_weight(center.a, tap.a, n, tap_uv);
        sum = sum + tap.rgb * w;
        weights = weights + w;
    }
    return vec4<f32>(sum / weights, center.a);
}

@fragment
fn fs_blur_h(in: FsOut) -> @location(0) vec4<f32> {
    return blur(in.uv, vec2<f32>(1.0, 0.0));
}

@fragment
fn fs_blur_v(in: FsOut) -> @location(0) vec4<f32> {
    return blur(in.uv, vec2<f32>(0.0, 1.0));
}

// Last frame's GI where this pixel was, rejected by depth, kept within what's around now.
@fragment
fn fs_temporal(in: FsOut) -> @location(0) vec4<f32> {
    let uv = low_uv(in.uv);
    let current = load_at(src_tex, uv);
    if (current.a <= 0.0 || gp.misc.x <= 0.0) {
        return current;
    }
    let world = world_at(uv, raw_depth(uv));
    let clip = gp.prev_view_proj * vec4<f32>(world, 1.0);
    if (clip.w <= 0.0) {
        return current;
    }
    let ndc = clip.xy / clip.w;
    let prev_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (outside(prev_uv)) {
        return current;
    }
    let expected = -(gp.prev_view * vec4<f32>(world, 1.0)).z;
    if (expected <= 0.0) {
        return current;
    }
    // Depth-aware bilinear history: each tap rejected before blending, at silhouettes.
    let pixel = prev_uv * gp.low.xy - 0.5;
    let base = floor(pixel);
    let f = fract(pixel);
    var history = vec3<f32>(0.0);
    var weights = 0.0;
    for (var y = 0; y < 2; y = y + 1) {
        for (var x = 0; x < 2; x = x + 1) {
            let tap_uv = low_uv((base + vec2<f32>(f32(x), f32(y)) + 0.5) * gp.low.zw);
            let tap = load_at(other_tex, tap_uv);
            let b = mix(1.0 - f, f, vec2<f32>(f32(x), f32(y)));
            let w = b.x * b.y * step(0.00001, tap.a)
                * saturate(1.0 - abs(tap.a - expected) / max(0.025, expected * 0.01));
            history = history + tap.rgb * w;
            weights = weights + w;
        }
    }
    if (weights < 0.05) {
        return current;
    }
    history = history / weights;
    // The five current taps around bound it: fewer trails when light or things change.
    var lo = current.rgb;
    var hi = current.rgb;
    let offsets = array<vec2<f32>, 4>(
        vec2<f32>(-1.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, -1.0),
        vec2<f32>(0.0, 1.0),
    );
    for (var i = 0; i < 4; i = i + 1) {
        let tap = load_at(src_tex, low_uv(uv + offsets[i] * gp.low.zw));
        if (tap.a > 0.0 && abs(tap.a - current.a) < max(0.025, current.a * 0.01)) {
            lo = min(lo, tap.rgb);
            hi = max(hi, tap.rgb);
        }
    }
    let margin = (hi - lo) * 0.15 + 0.001;
    history = clamp(history, max(vec3<f32>(0.0), lo - margin), hi + margin);
    // Less kept while the screen moves; this frame's depth kept, never blended.
    let motion = length((prev_uv - uv) * gp.low.xy);
    let w = gp.misc.x * saturate(weights) / (1.0 + motion * 0.1);
    return vec4<f32>(mix(current.rgb, history, w), current.a);
}

// The GI at this full-resolution pixel: its four low-resolution neighbours, by depth and
// normal (thin things in front without support get none rather than what's behind).
fn gathered(uv: vec2<f32>) -> vec3<f32> {
    let raw = raw_depth(uv);
    if (is_sky(raw)) {
        return vec3<f32>(0.0);
    }
    let depth = eye_depth(uv, raw);
    let n = normal_at(uv);
    let pixel = uv * gp.low.xy - 0.5;
    let base = floor(pixel);
    let f = fract(pixel);
    var sum = vec3<f32>(0.0);
    var weights = 0.0;
    for (var y = 0; y < 2; y = y + 1) {
        for (var x = 0; x < 2; x = x + 1) {
            let tap_uv = low_uv((base + vec2<f32>(f32(x), f32(y)) + 0.5) * gp.low.zw);
            let tap = load_at(src_tex, tap_uv);
            let b = mix(1.0 - f, f, vec2<f32>(f32(x), f32(y)));
            let w = b.x * b.y * geometry_weight(depth, tap.a, n, tap_uv);
            sum = sum + tap.rgb * w;
            weights = weights + w;
        }
    }
    return sum / max(weights, 0.0001) * gp.trace.w;
}

// Added to the lit image (or, debugging, in its place).
@fragment
fn fs_composite(in: FsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(gathered(in.uv), 0.0);
}

// The bounce kept under what a pixel has, by `keep` (0 to 1), each channel: a shadow takes
// its tint, at most doubling, rather than being lit up; a lit surface takes all of it (and a
// surface gets little of a colour it doesn't show, as if its own colour filtered it).
fn kept(gi: vec3<f32>, lit: vec3<f32>, keep: f32) -> vec3<f32> {
    let room = clamp(max(lit, vec3<f32>(0.0)) / max(gi, vec3<f32>(0.0001)), vec3<f32>(0.0), vec3<f32>(1.0));
    return gi * mix(vec3<f32>(1.0), room, keep);
}

// The scene's ambient light taken out (its estimate) and the GI put in, shadows kept.
@fragment
fn fs_ambient(in: FsOut) -> @location(0) vec4<f32> {
    let color = load_at(other_tex, in.uv);
    let raw = raw_depth(in.uv);
    if (is_sky(raw)) {
        return color;
    }
    let ambient = ambient_estimate(normal_at(in.uv));
    let gi = kept(gathered(in.uv), color.rgb, gp.misc.w);
    return vec4<f32>(max(color.rgb - ambient, vec3<f32>(0.0)) + gi, color.a);
}
