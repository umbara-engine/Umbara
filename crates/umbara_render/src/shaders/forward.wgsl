// The forward passes: depth/normal/motion prepass, opaque and transparent shading (Standard
// PBR or unlit), lit by clustered lights, shadows, image-based light and reflection probes.

struct VsOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
    @location(4) @interpolate(flat) instance: u32,
    @location(5) curr: vec4<f32>,
    @location(6) prev: vec4<f32>,
    @location(7) color: vec4<f32>,
    @location(8) uv1: vec2<f32>,
};

// The Wireframe debug view's edges, and the Overdraw one's layers (added up).
@fragment
fn fs_wireframe(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.55, 0.75, 1.0, 1.0);
}

@fragment
fn fs_overdraw(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.12, 0.05, 0.02, 1.0);
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let inst = in.object;
    let o = objects[inst];
    let sk = posed(in, o);
    var vi: VertexInput;
    vi.position = sk.pos;
    vi.normal = sk.normal;
    vi.tangent = vec4<f32>(sk.tangent, in.tangent.w);
    vi.uv = in.uv;
    vi.uv1 = in.uv1;
    vi.color = in.color;
    vi.world = (o.model * vec4<f32>(sk.pos, 1.0)).xyz;
    vi.time = frame.planes.z;
    vi.eye = object_eye(o, camera_eye(o));
    vi.origin = o.model[3].xyz;
    vi.to_object = transpose(o.normal);
    vi.wind = o.wind;
    let v = material_vertex(vi);
    let world = o.model * vec4<f32>(v.position, 1.0);
    var out: VsOut;
    out.clip = frame.view_proj * world;
    out.world = world.xyz;
    out.normal = (o.normal * vec4<f32>(v.normal, 0.0)).xyz;
    out.tangent = vec4<f32>((o.model * vec4<f32>(v.tangent.xyz, 0.0)).xyz, v.tangent.w);
    out.uv = material_uv(in.uv);
    out.uv1 = in.uv1;
    out.color = in.color;
    out.instance = inst;
    out.curr = frame.clean_view_proj * world;
    // Where it was: last frame's pose, moved as the vertex function moves it now.
    let before = sk.prev + (v.position - sk.pos);
    out.prev = frame.prev_view_proj * (o.prev_model * vec4<f32>(before, 1.0));
    return out;
}

// Where the camera is for the object `o`: the eye, or far back along an orthographic view.
fn camera_eye(o: Object) -> vec3<f32> {
    if (frame.eye.w > 0.5) {
        return o.model[3].xyz - frame.forward.xyz * 1.0e4;
    }
    return frame.eye.xyz;
}

// What the material's shader is given at this pixel.
fn surface_input(in: VsOut, front: bool) -> SurfaceInput {
    // A mirror's view: what's behind the mirror isn't drawn.
    if (dot(frame.clip_plane.xyz, in.world) + frame.clip_plane.w < 0.0) {
        discard;
    }
    var si: SurfaceInput;
    si.world = in.world;
    var n = normalize(in.normal);
    // A back face faces away from the front, unless the material says it's lit as the front
    // (foliage): then it's also seen as from the front's side (the view mirrored through the
    // surface), so a leaf lit from behind shows its lit side, as light through it would.
    let same_back = !front && (objects[in.instance].extra.w & 2u) != 0u;
    if (!front && !same_back) {
        n = -n;
    }
    si.normal = n;
    si.tangent = in.tangent;
    si.uv = in.uv;
    si.uv1 = in.uv1;
    si.color = in.color;
    if (frame.eye.w > 0.5) {
        si.view_dir = -frame.forward.xyz;
    } else {
        si.view_dir = normalize(frame.eye.xyz - in.world);
    }
    if (same_back) {
        si.view_dir = reflect(si.view_dir, n);
    }
    si.screen = in.clip.xy;
    si.screen_uv = in.clip.xy * frame.viewport.zw;
    si.depth = -(frame.view * vec4<f32>(in.world, 1.0)).z;
    si.time = frame.planes.z;
    let o = objects[in.instance];
    si.tint = o.tint;
    si.eye = object_eye(o, camera_eye(o));
    si.origin = o.model[3].xyz;
    si.to_object = transpose(o.normal);
    si.local = (si.to_object * vec4<f32>(in.world, 1.0)).xyz;
    return si;
}

// ---- Prepass: view-space normals and roughness, motion. ----

struct PrepassOut {
    @location(0) normal: vec4<f32>,
    @location(1) velocity: vec2<f32>,
};

@fragment
fn fs_prepass(in: VsOut, @builtin(front_facing) front: bool) -> PrepassOut {
    let m = material_surface(surface_input(in, front));
    clip_alpha(m.color.a);
    let vn = normalize((frame.view * vec4<f32>(m.normal, 0.0)).xyz);
    var out: PrepassOut;
    // Its alpha: roughness, or below 0 where decals don't land.
    let decals = (objects[in.instance].extra.w & 1u) != 0u;
    out.normal = vec4<f32>(vn, select(-1.0, 1.0 - m.smoothness, decals));
    // Where it was behind the eye last frame it has no place on last frame's screen (dividing
    // by w would flip it to the other side, or give infinities): no motion, then.
    out.velocity = vec2<f32>(0.0);
    if (in.prev.w > 1e-5) {
        let cu = in.curr.xy / in.curr.w;
        let pu = in.prev.xy / in.prev.w;
        out.velocity = (cu - pu) * vec2<f32>(0.5, -0.5);
    }
    return out;
}

// ---- Shadows. ----

// PCSS's taps: looking for blockers, then filtering (each a bilinear comparison).
const PCSS_SEARCH_TAPS: u32 = 16u;
const PCSS_FILTER_TAPS: u32 = 32u;
// Soft shadows wider than the default's: taps on a disc.
const SOFT_TAPS: u32 = 16u;

// Tap `i` of `n` on a Vogel disc (a golden-angle spiral: evenly spread at any count) of
// radius 1, turned by `phi`.
fn vogel(i: u32, n: u32, phi: f32) -> vec2<f32> {
    let r = sqrt((f32(i) + 0.5) / f32(n));
    let a = f32(i) * 2.39996323 + phi;
    return r * vec2<f32>(cos(a), sin(a));
}

// Interleaved gradient noise: a different turn of the disc per pixel (its grain is fine and
// even). With temporal anti-aliasing (the frame jittered) it moves on each frame, so frames
// average it away: the same every frame, it stayed as grain, smeared as the view moved.
fn noise_angle(frag: vec2<f32>) -> f32 {
    var p = frag;
    if (any(frame.jitter.xy != vec2<f32>(0.0))) {
        p = p + 5.588238 * f32(u32(frame.planes.w) % 64u);
    }
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715)))) * 6.2831853;
}

// How much taller than wide a directional cascade is on the ground, for each of its uv's units
// (1, its width over its height): its rectangle, fitted to the view, needn't be square.
fn tile_aspect(t: ShadowTile) -> vec2<f32> {
    if (t.params.w < 0.5) {
        return vec2<f32>(1.0);
    }
    let sx = length(vec3<f32>(t.view_proj[0].x, t.view_proj[1].x, t.view_proj[2].x));
    let sy = length(vec3<f32>(t.view_proj[0].y, t.view_proj[1].y, t.view_proj[2].y));
    return vec2<f32>(1.0, sy / max(sx, 1e-8));
}

// A tile of the cascades (layer) or of the atlas, compared at `uv`.
fn cmp_tap(cascade: bool, layer: i32, uv: vec2<f32>, depth: f32) -> f32 {
    if (cascade) {
        return textureSampleCompareLevel(shadow_cascades, shadow_cmp, uv, layer, depth);
    }
    return textureSampleCompareLevel(shadow_atlas, shadow_cmp, uv, depth);
}

fn depth_tap(cascade: bool, layer: i32, uv: vec2<f32>) -> f32 {
    if (cascade) {
        let size = vec2<f32>(textureDimensions(shadow_cascades));
        return textureLoad(shadow_cascades, vec2<i32>(uv * size), layer, 0);
    }
    let size = vec2<f32>(textureDimensions(shadow_atlas));
    return textureLoad(shadow_atlas, vec2<i32>(uv * size), 0);
}

// Linear distance from the light of a depth in tile `t`.
fn linear_depth(t: ShadowTile, d: f32) -> f32 {
    let n = t.params.y;
    let f = t.params.z;
    if (t.params.w > 0.5) {
        return n + d * (f - n);
    }
    return n * f / (f - d * (f - n));
}

// How lit a point is by a light's shadow tile: 1 lit, 0 shadowed. `filter_mode` 0 hard, 1 soft,
// 2 pcss; `size` the light's (see Light::size).
fn shadow_tile(
    tile_index: u32,
    cascade: bool,
    layer: i32,
    world: vec3<f32>,
    filter_mode: u32,
    size: f32,
    bias: f32,
    frag: vec2<f32>,
) -> f32 {
    let t = shadow_tiles[tile_index];
    let p = t.view_proj * vec4<f32>(world, 1.0);
    let ndc = p.xyz / p.w;
    var local = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (any(local < vec2<f32>(0.0)) || any(local > vec2<f32>(1.0)) || ndc.z > 1.0) {
        return 1.0;
    }
    var dims: vec2<f32>;
    if (cascade) {
        dims = vec2<f32>(textureDimensions(shadow_cascades));
    } else {
        dims = vec2<f32>(textureDimensions(shadow_atlas));
    }
    let texel = 1.0 / dims;
    let rect = t.rect;
    // Taps stay inside the tile.
    let lo = rect.xy + texel * 1.5;
    let hi = rect.xy + rect.zw - texel * 1.5;
    let uv = rect.xy + local * rect.zw;
    let depth = ndc.z - bias;
    // How wide soft edges are (the project's shadow softness; 0: every shadow hard).
    let softness = frame.misc.x;
    if (filter_mode == 0u || softness <= 0.0) {
        return cmp_tap(cascade, layer, clamp(uv, lo, hi), depth);
    }
    if (filter_mode == 1u) {
        if (softness <= 1.0) {
            // A 3×3 grid of bilinear comparisons: a smooth 4×4 tent.
            var sum = 0.0;
            for (var y = -1; y <= 1; y++) {
                for (var x = -1; x <= 1; x++) {
                    let o = vec2<f32>(f32(x), f32(y)) * texel * 1.25 * softness;
                    sum = sum + cmp_tap(cascade, layer, clamp(uv + o, lo, hi), depth);
                }
            }
            return sum / 9.0;
        }
        // Wider: a disc of taps turned a different way each pixel (a grid this wide would
        // show its pattern).
        let phi = noise_angle(frag);
        let radius = texel * 1.9 * softness;
        var sum = 0.0;
        for (var i = 0u; i < SOFT_TAPS; i++) {
            let o = vogel(i, SOFT_TAPS, phi) * radius;
            sum = sum + cmp_tap(cascade, layer, clamp(uv + o, lo, hi), depth);
        }
        return sum / f32(SOFT_TAPS);
    }
    // PCSS: how far the blockers are sets how wide the penumbra is: hard where an object
    // touches what it shades, softer the further the shadow falls.
    let phi = noise_angle(frag);
    let recv = linear_depth(t, depth);
    var search: f32;
    if (t.params.w > 0.5) {
        // Directional: the light's angle across the depth range, over the tile's width.
        search = tan(size) * (t.params.z - t.params.y) * 0.08 / max(t.params.x, 1e-4);
    } else {
        search = size * t.params.x * (recv - t.params.y) / max(recv, 1e-4);
    }
    // Widths on the ground: in uv, as far across its height as its width.
    let aspect = tile_aspect(t);
    let search_uv = clamp(vec2<f32>(search * rect.z) * aspect, texel, vec2<f32>(rect.z * 0.08));
    var blockers = 0.0;
    var count = 0.0;
    for (var i = 0u; i < PCSS_SEARCH_TAPS; i++) {
        let o = vogel(i, PCSS_SEARCH_TAPS, phi) * search_uv;
        let d = depth_tap(cascade, layer, clamp(uv + o, lo, hi));
        if (d < depth) {
            blockers = blockers + linear_depth(t, d);
            count = count + 1.0;
        }
    }
    if (count < 0.5) {
        return 1.0;
    }
    let blocker = blockers / count;
    var penumbra: f32;
    if (t.params.w > 0.5) {
        penumbra = (recv - blocker) * tan(size) / max(t.params.x, 1e-4);
    } else {
        penumbra = size * (recv - blocker) / max(blocker, 1e-4) * t.params.x / max(recv, 1e-4);
    }
    // Never sharper than Soft: at contact, its width (times the softness).
    let radius = clamp(
        vec2<f32>(penumbra * rect.z) * aspect,
        texel * 2.5 * softness,
        vec2<f32>(rect.z * 0.1),
    );
    var sum = 0.0;
    for (var i = 0u; i < PCSS_FILTER_TAPS; i++) {
        let o = vogel(i, PCSS_FILTER_TAPS, phi) * radius;
        sum = sum + cmp_tap(cascade, layer, clamp(uv + o, lo, hi), depth);
    }
    return sum / f32(PCSS_FILTER_TAPS);
}

fn light_shadow(l: GpuLight, world: vec3<f32>, n: vec3<f32>, view_z: f32, frag: vec2<f32>) -> f32 {
    let first = l.params.y;
    if (first < 0.0) {
        return 1.0;
    }
    let filter_mode = u32(l.params.w);
    let kind = u32(l.direction.w);
    var s = 1.0;
    if (kind == 0u) {
        let d = -view_z;
        if (d > frame.counts.w) {
            return 1.0;
        }
        let cascades = u32(frame.counts.z);
        var c = 0u;
        for (var i = 0u; i < cascades; i++) {
            if (d > frame.cascade_splits[i]) {
                c = i + 1u;
            }
        }
        c = min(c, cascades - 1u);
        let t = shadow_tiles[u32(first) + c];
        // A texel's widest side on the ground (a cascade's rectangle may be taller).
        let world_h = t.params.x / tile_aspect(t).y;
        let texel_world = max(t.params.x, world_h) / f32(textureDimensions(shadow_cascades).x);
        let p = world + n * l.shadow.y * texel_world * 2.0;
        s = shadow_tile(u32(first) + c, true, i32(c), p, filter_mode, l.shadow.z, l.shadow.x * 0.002, frag);
        // Fade out towards the shadow distance.
        let fade = saturate((frame.counts.w - d) / (frame.counts.w * 0.1));
        s = mix(1.0, s, fade);
    } else {
        var tile = u32(first);
        let to = world - l.position.xyz;
        if (kind == 1u || kind == 5u) {
            // The cube face the point is on (a point or tube light's): +X, -X, +Y, -Y, +Z, -Z.
            let a = abs(to);
            if (a.x >= a.y && a.x >= a.z) {
                tile = tile + select(1u, 0u, to.x > 0.0);
            } else if (a.y >= a.z) {
                tile = tile + select(3u, 2u, to.y > 0.0);
            } else {
                tile = tile + select(5u, 4u, to.z > 0.0);
            }
        }
        let dist = length(to);
        let t = shadow_tiles[tile];
        // Straight (a box's): its texels as wide everywhere.
        var texel_world = dist / (t.params.x * f32(textureDimensions(shadow_atlas).x) * t.rect.z);
        if (t.params.w > 0.5) {
            texel_world = t.params.x / (f32(textureDimensions(shadow_atlas).x) * t.rect.z);
        }
        let p = world + n * l.shadow.y * texel_world * 1.5;
        s = shadow_tile(tile, false, 0, p, filter_mode, l.shadow.z, l.shadow.x * 0.0005, frag);
    }
    return mix(1.0, s, l.params.z);
}

// ---- Lighting. ----

// A point being lit.
struct Lit {
    world: vec3<f32>,
    n: vec3<f32>,
    v: vec3<f32>,
    // The base colour, metallic and smoothness as the material gave them.
    color: vec3<f32>,
    metallic: f32,
    smoothness: f32,
    albedo: vec3<f32>,
    f0: vec3<f32>,
    roughness: f32,
    alpha: f32,
    occlusion: f32,
    // Subsurface (w 0: none) and thickness, as the material gave them.
    subsurface: vec4<f32>,
    thickness: f32,
    // The reflectance at grazing angles (1, but for a material with Specular below full).
    f90: f32,
    // Standard's layers (zero: none). Clearcoat: x strength, y roughness; and its normal.
    coat: vec2<f32>,
    coat_n: vec3<f32>,
    // Sheen: rgb colour, w roughness.
    sheen: vec4<f32>,
    // Anisotropy: xyz the direction highlights stretch along, w how much.
    aniso: vec4<f32>,
};

fn d_ggx(noh: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = noh * noh * (a2 - 1.0) + 1.0;
    // d is at least a2 (noh at most 1): only a roughness of 0 makes it 0. An epsilon added
    // (1e-7) held the peak of the smoothest surfaces (roughness 0.03: 393,000) at 8.
    return a2 / max(PI * d * d, 1e-20);
}

fn v_smith(nov: f32, nol: f32, a: f32) -> f32 {
    // Height-correlated Smith, the cheap form.
    let gv = nol * (nov * (1.0 - a) + a);
    let gl = nov * (nol * (1.0 - a) + a);
    return 0.5 / max(gv + gl, 1e-5);
}

fn f_schlick(f0: vec3<f32>, voh: f32) -> vec3<f32> {
    // pow of a negative number is NaN: voh a hair past 1 (rounding) made one.
    let f = pow(saturate(1.0 - voh), 5.0);
    return f0 + (vec3<f32>(1.0) - f0) * f;
}

// Schlick's Fresnel towards `f90` at grazing angles (1 but for Specular below full).
fn f_schlick90(f0: vec3<f32>, f90: f32, voh: f32) -> vec3<f32> {
    let f = pow(saturate(1.0 - voh), 5.0);
    return f0 + (vec3<f32>(f90) - f0) * f;
}

// Split-sum environment BRDF, fitted (no lookup texture: one less read on phones).
fn env_brdf(f0: vec3<f32>, roughness: f32, nov: f32) -> vec3<f32> {
    let ab = env_brdf_ab(roughness, nov);
    return f0 * ab.x + ab.y;
}

// Its scale of F0 (x) and of F90 (y).
fn env_brdf_ab(roughness: f32, nov: f32) -> vec2<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = roughness * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * nov)) * r.x + r.y;
    return vec2<f32>(-1.04, 1.04) * a004 + r.zw;
}

// ---- Standard's layers. ----

// A clearcoat's Fresnel (a varnish's 4% straight on).
fn coat_fresnel(voh: f32) -> f32 {
    return 0.04 + 0.96 * pow(saturate(1.0 - voh), 5.0);
}

// A clearcoat's visibility (Kelemen's, cheap: a coat is smooth).
fn v_kelemen(loh: f32) -> f32 {
    return 0.25 / max(loh * loh, 1e-4);
}

// Sheen's distribution (Estevez and Kulla's "Charlie"): the light of fibres standing out of
// cloth, brightest where the surface turns away.
fn d_charlie(noh: f32, roughness: f32) -> f32 {
    let inv = 1.0 / max(roughness * roughness, 1e-3);
    let sin2 = max(1.0 - noh * noh, 0.0078125);
    return (2.0 + inv) * pow(sin2, inv * 0.5) / (2.0 * PI);
}

// Sheen's visibility (Neubelt and Pettineo's).
fn v_neubelt(nov: f32, nol: f32) -> f32 {
    return saturate(1.0 / (4.0 * (nol + nov - nol * nov)));
}

// How much of the light coming from the view's way a white sheen of `roughness` gives back
// (its directional albedo), fitted to the integral of the two above.
fn sheen_albedo(nov: f32, roughness: f32) -> f32 {
    let r = max(roughness, 0.05);
    return saturate(exp(1.045 - 3.088 * r + 1.513 * r * r - (2.192 + 0.789 / r - 1.699 * r) * nov));
}

// What a sheen leaves of the light of the surface under it: what it reflects itself taken
// out, so cloth isn't brighter than the light falling on it.
fn sheen_keep(s: Lit, nov: f32) -> f32 {
    let peak = max(max(s.sheen.r, s.sheen.g), s.sheen.b);
    return 1.0 - peak * sheen_albedo(nov, s.sheen.w);
}

// Anisotropic GGX with its visibility (as KHR_materials_anisotropy has them): highlights
// rougher along the direction (`aniso.xyz`), as smooth as the surface across it.
fn aniso_specular(s: Lit, l_dir: vec3<f32>, h: vec3<f32>, nov: f32, nol: f32) -> f32 {
    let t = s.aniso.xyz;
    let b = cross(s.n, t);
    let at = mix(s.alpha, 1.0, s.aniso.w * s.aniso.w);
    let ab = s.alpha;
    let a2 = at * ab;
    let d = vec3<f32>(ab * dot(t, h), at * dot(b, h), a2 * dot(s.n, h));
    let w2 = a2 / max(dot(d, d), 1e-20);
    let dist = a2 * w2 * w2 / PI;
    let lv = nol * length(vec3<f32>(at * dot(t, s.v), ab * dot(b, s.v), nov));
    let ll = nov * length(vec3<f32>(at * dot(t, l_dir), ab * dot(b, l_dir), nol));
    return dist * 0.5 / max(lv + ll, 1e-5);
}

// The direction an anisotropic surface reflects its surroundings from: its normal bent
// across the direction it stretches highlights along, the more the smoother it is (the glTF
// sample viewer's approximation).
fn aniso_reflection(s: Lit) -> vec3<f32> {
    let b = cross(s.n, s.aniso.xyz);
    let across = cross(cross(b, s.v), b);
    if (dot(across, across) < 1e-8) {
        return reflect(-s.v, s.n);
    }
    let a = pow(1.0 - s.aniso.w * (1.0 - s.roughness), 4.0);
    return reflect(-s.v, normalize(mix(normalize(across), s.n, a)));
}

// What's seen through a transmissive surface at `world`: the opaque scene behind it, bent
// through the object's thickness (straight through where it has none: thin glass), blurred
// as rough as the surface is (the copy's smaller levels), and dimmed on its way through by
// the attenuation colour (Beer's law).
fn transmitted(s: Lit, l: MatLayers, o: Object, world: vec3<f32>) -> vec3<f32> {
    let ior = max(l.transmission.y, 1.0);
    let scale = (length(o.model[0].xyz) + length(o.model[1].xyz) + length(o.model[2].xyz)) / 3.0;
    let thickness = max(l.transmission.z, 0.0) * scale;
    var exit = world;
    let bent = refract(-s.v, s.n, 1.0 / ior);
    if (thickness > 0.0 && dot(bent, bent) > 1e-8) {
        exit = world + normalize(bent) * thickness;
    }
    let clip = frame.view_proj * vec4<f32>(exit, 1.0);
    let uv = clip.xy / max(clip.w, 1e-6) * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    let width = f32(textureDimensions(scene_color_map).x);
    let rough = saturate((s.roughness - 0.03) / 0.97);
    let lod = log2(width) * rough * saturate(ior * 2.0 - 2.0);
    let at = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0));
    var behind = textureSampleLevel(scene_color_map, linear_clamp, at, lod).rgb;
    if (thickness > 0.0 && l.transmission.w > 0.0) {
        let k = thickness / l.transmission.w;
        behind = behind * pow(max(l.attenuation, vec3<f32>(1e-4)), vec3<f32>(k));
    }
    return behind;
}

// The half vector between the light's direction and the eye's: the normal where the two are
// opposite (looking at a light straight through a leaf), which has none.
fn half_vector(l_dir: vec3<f32>, v: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let h = l_dir + v;
    let len2 = dot(h, h);
    return select(n, h * inverseSqrt(max(len2, 1e-20)), len2 > 1e-10);
}

fn direct(s: Lit, l_dir: vec3<f32>, radiance: vec3<f32>, highlights: bool) -> vec3<f32> {
    let nol = max(dot(s.n, l_dir), 0.0);
    if (nol <= 0.0) {
        return vec3<f32>(0.0);
    }
    let h = half_vector(l_dir, s.v, s.n);
    let nov = max(dot(s.n, s.v), 1e-4);
    let noh = max(dot(s.n, h), 0.0);
    let voh = max(dot(s.v, h), 0.0);
    let f = f_schlick90(s.f0, s.f90, voh);
    var spec = vec3<f32>(0.0);
    if (highlights) {
        if (s.aniso.w > 0.0) {
            spec = aniso_specular(s, l_dir, h, nov, nol) * f;
        } else {
            spec = d_ggx(noh, s.alpha) * v_smith(nov, nol, s.alpha) * f;
        }
    }
    let diffuse = s.albedo * (vec3<f32>(1.0) - f) / PI;
    var c = (diffuse + spec) * nol;
    // Sheen over it (cloth): its own lobe, what it reflects taken from the base.
    if (any(s.sheen.rgb > vec3<f32>(0.0))) {
        let sheen = s.sheen.rgb * d_charlie(noh, s.sheen.w) * v_neubelt(nov, nol);
        c = c * sheen_keep(s, nov) + sheen * nol;
    }
    // A clearcoat over all of it (car paint, varnish): a second highlight, on the mesh's own
    // normal; under it, what its reflection leaves.
    if (s.coat.x > 0.0) {
        let fc = coat_fresnel(voh) * s.coat.x;
        c = c * (1.0 - fc);
        if (highlights) {
            let cnol = saturate(dot(s.coat_n, l_dir));
            let cnoh = saturate(dot(s.coat_n, h));
            c = c + d_ggx(cnoh, s.coat.y * s.coat.y) * v_kelemen(voh) * fc * cnol;
        }
    }
    return c * radiance;
}

// A light on a surface light goes in under (skin, wax, leaves): its diffuse light wraps past
// where the surface turns away, wider in the channels its subsurface colour holds (skin
// reddens towards its shadows, its lit side as it was: Green's wrapped lighting, a channel
// each); its
// shadow's edge softened the same way; and from behind, light through it where it's thin,
// tinted and spread round the light's direction (translucency, after Barré-Brisebois).
fn subsurface_direct(s: Lit, l_dir: vec3<f32>, radiance: vec3<f32>, shadow: f32, highlights: bool) -> vec3<f32> {
    let p = subsurface_parts(s, l_dir, radiance, shadow, highlights, 1.0);
    return p.diffuse + p.rest;
}

// A light on a surface light goes under, in two: the diffuse light (what scatters under
// it) and the rest (highlights, and light through it). `wrap`: how much of the light's
// wrapping round it does itself (1: all of it; screen-space subsurface spreads the rest).
struct SubsurfaceParts {
    diffuse: vec3<f32>,
    rest: vec3<f32>,
};

fn subsurface_parts(s: Lit, l_dir: vec3<f32>, radiance: vec3<f32>, shadow: f32, highlights: bool, wrap: f32) -> SubsurfaceParts {
    let raw = dot(s.n, l_dir);
    let nol = max(raw, 0.0);
    let w = s.subsurface.rgb * s.subsurface.w * wrap;
    let wrapped = saturate((vec3<f32>(raw) + w) / (1.0 + w));
    // Light scattered under the shadow's edge: softer where it spreads more. Only within the
    // edge (where it's partly lit): a shadow's faint leaks, raised by a power, would light
    // its whole dark side.
    let soft = min(vec3<f32>(shadow) + shadow * (1.0 - shadow) * 2.0 * w, vec3<f32>(1.0));
    let h = half_vector(l_dir, s.v, s.n);
    let nov = max(dot(s.n, s.v), 1e-4);
    let noh = max(dot(s.n, h), 0.0);
    let voh = max(dot(s.v, h), 0.0);
    let f = f_schlick(s.f0, voh);
    var spec = vec3<f32>(0.0);
    if (highlights && nol > 0.0) {
        spec = d_ggx(noh, s.alpha) * v_smith(nov, nol, s.alpha) * f * nol * shadow;
    }
    let diffuse = s.albedo * (vec3<f32>(1.0) - f) / PI * wrapped * soft;
    // Through it, from behind: most along the light's way, bent by the surface's normal.
    let through = 1.0 - saturate(s.thickness);
    var back = vec3<f32>(0.0);
    if (through > 0.0) {
        let bent = normalize(l_dir + s.n * 0.4);
        let along = pow(saturate(dot(s.v, -bent)), 4.0) * 0.75 + saturate(-raw) * 0.25;
        // A thin surface lets light through even where its own back is in shadow.
        let lit = mix(shadow, 1.0, through);
        back = s.subsurface.rgb * s.color * along * through * through * lit / PI;
    }
    return SubsurfaceParts(diffuse * radiance, (spec + back) * radiance);
}

// A rectangle or disc light's light on a surface: the diffuse part from its exact shape
// (Lambert's form factor of a polygon), the highlight from the point on it the reflection
// meets (Karis's representative point), widened as a sphere as big would and kept as bright
// overall. Its colour is its brightness: a white surface it fills the view of shows it.
// `split`: skin's diffuse light apart (to be spread across the screen), the rest in `rest`.
fn area_light(s: Lit, si: SurfaceInput, l: GpuLight, world: vec3<f32>, highlights: bool, shadow: f32, split: bool) -> SubsurfaceParts {
    var none: SubsurfaceParts;
    none.diffuse = vec3<f32>(0.0);
    none.rest = vec3<f32>(0.0);
    let facing = normalize(l.direction.xyz);
    let right = normalize(l.extra.yzw);
    let up = normalize(cross(facing, right));
    let hw = l.color.w;
    let hh = l.params.x;
    let center = l.position.xyz;
    // It shines one way, out to its range.
    let rel = world - center;
    if (dot(rel, facing) <= 0.0 || hw <= 0.0 || hh <= 0.0) {
        return none;
    }
    let r = length(rel) / max(l.position.w, 1e-3);
    let window = saturate(1.0 - r * r * r * r);
    let fade = window * window;
    if (fade <= 0.0) {
        return none;
    }
    let radiance = l.color.rgb / PI;
    // A disc: an ellipse, as a polygon of 12 sides as big (its corners a little further out).
    let disc = u32(l.direction.w) == 4u;
    let sides = select(4u, 12u, disc);
    var corners: array<vec3<f32>, 12>;
    if (disc) {
        let grow = 1.0233;
        for (var i = 0u; i < 12u; i++) {
            let a = f32(i) * (2.0 * PI / 12.0);
            corners[i] = center + right * (cos(a) * hw * grow) + up * (sin(a) * hh * grow);
        }
    } else {
        corners[0] = center - right * hw - up * hh;
        corners[1] = center + right * hw - up * hh;
        corners[2] = center + right * hw + up * hh;
        corners[3] = center - right * hw + up * hh;
    }
    // Its sign as seen facing the light square on (the corners' winding): a shape mostly
    // below the surface's horizon comes out the other way, and lights nothing.
    var form = 0.0;
    var square = 0.0;
    for (var i = 0u; i < sides; i++) {
        let a = normalize(corners[i] - world);
        let b = normalize(corners[(i + 1u) % sides] - world);
        let cr = cross(a, b);
        let len = length(cr);
        if (len > 1e-6) {
            let arc = acos(clamp(dot(a, b), -1.0, 1.0)) * cr / len;
            form = form + dot(arc, s.n);
            square = square + dot(arc, -facing);
        }
    }
    form = saturate(form * sign(square) / (2.0 * PI));
    let to_c = normalize(center - world);
    // The light toward its middle, as bright as the shape gives (Standard's cosine takes the
    // division back). Skin wraps its light past where that cosine ends: divided by nearly
    // nothing there, its edge would flare (red, as its light goes further).
    let skin = s.subsurface.w > 0.0;
    let nol = select(max(dot(s.n, to_c), 1e-3), max(dot(s.n, to_c), 0.25), skin);
    let e = radiance * (PI * form / nol) * fade * area_cookie(l, world);
    var out = none;
    if (split) {
        out = subsurface_parts(s, to_c, e, shadow, false, 0.3);
    } else {
        out.rest = material_light(s, si, to_c, e, shadow, 3u, false);
    }
    if (highlights) {
        // Where the reflection meets the light's plane, kept on the rectangle.
        let refl = reflect(-s.v, s.n);
        var q = center;
        let dn = dot(refl, facing);
        if (abs(dn) > 1e-4) {
            let t = dot(center - world, facing) / dn;
            if (t > 0.0) {
                q = world + refl * t;
            }
        }
        let d = q - center;
        var x = dot(d, right);
        var y = dot(d, up);
        // Kept on the shape: the rectangle, or the ellipse.
        var shape_area = 4.0 * hw * hh;
        if (disc) {
            let e = length(vec2<f32>(x / hw, y / hh));
            if (e > 1.0) {
                x = x / e;
                y = y / e;
            }
            shape_area = PI * hw * hh;
        } else {
            x = clamp(x, -hw, hw);
            y = clamp(y, -hh, hh);
        }
        q = center + right * x + up * y;
        let to_q = q - world;
        let dq = max(length(to_q), 1e-3);
        let ld = to_q / dq;
        let alpha = clamp(s.alpha + sqrt(hw * hh) / (2.0 * dq), s.alpha, 1.0);
        var sp = s;
        sp.albedo = vec3<f32>(0.0);
        sp.color = vec3<f32>(0.0);
        sp.alpha = alpha;
        sp.roughness = sqrt(alpha);
        // (its sheen is in the diffuse part's)
        sp.sheen = vec4<f32>(0.0);
        let keep = (s.alpha / alpha) * (s.alpha / alpha);
        var eq = radiance * shape_area * max(dot(-ld, facing), 0.0) / (dq * dq);
        // Its cookie where the highlight comes from, as blurred as the highlight's spread.
        if (l.cookie.x > 0.5) {
            let lod = log2(max(256.0 * alpha * dq / (2.0 * max(hw, hh)), 1.0));
            eq = eq * light_cookie(l, vec2<f32>(x / hw, -y / hh) * 0.5 + 0.5, min(lod, 8.0));
        }
        out.rest = out.rest + material_light(sp, si, ld, eq * keep * fade, shadow, 3u, true);
    }
    return out;
}

// A tube light's light on a surface: its colour as a point light's, spread evenly along its
// length (`right`, half of it in `color.w`; its radius in `params.x`). The diffuse part is
// the line's exactly (the integral of its points' light, their direction summed; its
// radius keeps it finite on its axis), the highlight from the point on it nearest the
// reflection (Karis's), widened by its radius and dimmed by how much of the line the
// highlight's lobe takes in.
fn tube_light(s: Lit, si: SurfaceInput, l: GpuLight, world: vec3<f32>, highlights: bool, shadow: f32, split: bool) -> SubsurfaceParts {
    var none: SubsurfaceParts;
    none.diffuse = vec3<f32>(0.0);
    none.rest = vec3<f32>(0.0);
    let u = normalize(l.extra.yzw);
    let half_len = max(l.color.w, 1e-4);
    let radius = max(l.params.x, 0.0);
    let center = l.position.xyz;
    let r = length(world - center) / max(l.position.w, 1e-3);
    let window = saturate(1.0 - r * r * r * r);
    let fade = window * window;
    if (fade <= 0.0) {
        return none;
    }
    // From the surface: the line's start, along it to its end.
    let a = center - u * half_len - world;
    let along = dot(a, u);
    let h = a - u * along;
    let h2 = dot(h, h) + radius * radius + 1e-6;
    let s0 = along;
    let s1 = along + 2.0 * half_len;
    let p0 = sqrt(s0 * s0 + h2);
    let p1 = sqrt(s1 * s1 + h2);
    // The sum of (point - surface) / distance³ along it.
    let v = h * ((s1 / p1 - s0 / p0) / h2) + u * (1.0 / p0 - 1.0 / p1);
    let per_meter = l.color.rgb / (2.0 * half_len);
    let vl = length(v);
    let to_c = select(normalize(center - world), v / max(vl, 1e-8), vl > 1e-8);
    let e_n = per_meter * max(dot(s.n, v), 0.0) * fade;
    let skin = s.subsurface.w > 0.0;
    let nol = select(max(dot(s.n, to_c), 1e-3), max(dot(s.n, to_c), 0.25), skin);
    let e = e_n / nol;
    var out = none;
    if (split) {
        out = subsurface_parts(s, to_c, e, shadow, false, 0.3);
    } else {
        out.rest = material_light(s, si, to_c, e, shadow, 5u, false);
    }
    if (highlights) {
        let refl = reflect(-s.v, s.n);
        let l0 = a;
        let ld = u * (2.0 * half_len);
        let rold = dot(refl, ld);
        let denom = dot(ld, ld) - rold * rold;
        var t = 0.5;
        if (abs(denom) > 1e-6) {
            t = saturate((dot(refl, l0) * rold - dot(l0, ld)) / denom);
        }
        let to_q = l0 + ld * t;
        let dq = max(length(to_q), 1e-3);
        let lq = to_q / dq;
        let alpha = clamp(s.alpha + radius / (2.0 * dq), s.alpha, 1.0);
        let along_lobe = min(s.alpha + half_len / dq, 1.0);
        var sp = s;
        sp.albedo = vec3<f32>(0.0);
        sp.color = vec3<f32>(0.0);
        sp.alpha = alpha;
        sp.roughness = sqrt(alpha);
        // (its sheen is in the diffuse part's)
        sp.sheen = vec4<f32>(0.0);
        let keep = (s.alpha / alpha) * (s.alpha / alpha) * (s.alpha / along_lobe);
        let eq = l.color.rgb / (dq * dq);
        out.rest = out.rest + material_light(sp, si, lq, eq * keep * fade, shadow, 5u, true);
    }
    return out;
}

// How much of a pyramid's (6) or box's (7) beam reaches `world`: 1 inside, 0 outside, its
// edges a hair soft (against aliasing). A pyramid's sides' slopes in `color.w` (across, along
// `extra.yzw`) and `params.x` (up); a box's half width and height there, its depth in
// `shadow.z`.
// A light's cookie where it reaches `world`: across a spot's or pyramid's beam, over a box's
// face, repeating across the world for a directional light; white for the rest (and without
// one).
fn beam_cookie(l: GpuLight, world: vec3<f32>) -> vec3<f32> {
    if (l.cookie.x < 0.5) {
        return vec3<f32>(1.0);
    }
    let kind = u32(l.direction.w);
    let f = normalize(l.direction.xyz);
    let right = normalize(l.extra.yzw);
    let up = normalize(cross(f, right));
    if (kind == 0u) {
        let across = vec2<f32>(dot(world, right) / l.cookie.y, -dot(world, up) / l.cookie.z);
        return light_cookie(l, fract(across + 0.5), 0.0);
    }
    let rel = world - l.position.xyz;
    let z = max(dot(rel, f), 1e-4);
    var x = dot(rel, right);
    var y = dot(rel, up);
    if (kind == 2u) {
        // The cone's square: its edge where the outer angle is.
        let c = clamp(l.params.x, 0.01, 0.9999);
        let t = sqrt(1.0 - c * c) / c;
        x = x / (z * t);
        y = y / (z * t);
    } else if (kind == 6u) {
        x = x / (z * max(l.color.w, 1e-4));
        y = y / (z * max(l.params.x, 1e-4));
    } else if (kind == 7u) {
        x = x / max(l.color.w, 1e-4);
        y = y / max(l.params.x, 1e-4);
    } else {
        return vec3<f32>(1.0);
    }
    return light_cookie(l, vec2<f32>(x, -y) * 0.5 + 0.5, 0.0);
}

// A rectangle's or disc's cookie seen from `world`: its picture where the point faces it
// (blurrier the further the point is, as the light reaching it comes from more of it), for
// its diffuse light.
fn area_cookie(l: GpuLight, world: vec3<f32>) -> vec3<f32> {
    if (l.cookie.x < 0.5) {
        return vec3<f32>(1.0);
    }
    let facing = normalize(l.direction.xyz);
    let right = normalize(l.extra.yzw);
    let up = normalize(cross(facing, right));
    let hw = max(l.color.w, 1e-4);
    let hh = max(l.params.x, 1e-4);
    let d = world - l.position.xyz;
    let uv = clamp(vec2<f32>(dot(d, right) / hw, -dot(d, up) / hh), vec2<f32>(-1.0), vec2<f32>(1.0));
    let lod = log2(max(256.0 * dot(d, facing) / (2.0 * max(hw, hh)), 1.0));
    return light_cookie(l, uv * 0.5 + 0.5, min(lod, 8.0));
}

fn shaped_beam(l: GpuLight, world: vec3<f32>) -> f32 {
    let f = normalize(l.direction.xyz);
    let right = normalize(l.extra.yzw);
    let up = normalize(cross(f, right));
    let rel = world - l.position.xyz;
    let z = dot(rel, f);
    if (z <= 0.0) {
        return 0.0;
    }
    var x = abs(dot(rel, right));
    var y = abs(dot(rel, up));
    if (u32(l.direction.w) == 6u) {
        x = x / z;
        y = y / z;
    } else if (z > l.shadow.z) {
        return 0.0;
    }
    let ex = 1.0 - smoothstep(l.color.w * 0.98, l.color.w, x);
    let ey = 1.0 - smoothstep(l.params.x * 0.98, l.params.x, y);
    return ex * ey;
}

fn attenuation(dist: f32, range: f32) -> f32 {
    // Inverse square, brought smoothly to 0 at the range.
    let r = dist / max(range, 1e-3);
    let window = saturate(1.0 - r * r * r * r);
    return window * window / max(dist * dist, 1e-4);
}

// The ambient light where the object is: its light probes' when it's among them (see
// light_probes.rs), the sky's otherwise.
fn object_ambient(o: Object, n: vec3<f32>, uv1: vec2<f32>, world: vec3<f32>) -> vec3<f32> {
    // Baked into its lightmap.
    if (o.sh[6].w > 0.5) {
        let at = uv1 * vec2<f32>(o.sh[2].w, o.sh[3].w) + vec2<f32>(o.sh[4].w, o.sh[5].w);
        return textureSampleLevel(lightmap_map, linear_clamp, at, 0.0).rgb;
    }
    // Realtime global illumination per pixel: its light where this surface is on screen
    // (an opaque one: a blended or transmissive surface's pixel has what's behind it), or
    // its cache's where it isn't (glass, a view with no per-pixel light of its own: the
    // reflection probes' captures).
    if (ddgi_grid.counts.w < 0.0) {
        if (ddgi_grid.origin.x > 0.0 && !has_flag(16u | 32u | 128u | 16384u)) {
            let g = per_pixel_gi(world);
            if (g.w > 0.0) {
                return g.rgb * -ddgi_grid.counts.w;
            }
        }
        let c = gi_cache_light(world, n, ddgi_grid.counts.xyz);
        if (c.w > 0.0) {
            return c.rgb * -ddgi_grid.counts.w;
        }
    }
    // Realtime global illumination's probes round it.
    if (ddgi_grid.counts.w > 0.0) {
        let g = ddgi_irradiance(world, n);
        if (g.w > 0.0) {
            return g.rgb * ddgi_grid.counts.w;
        }
    }
    if (o.sh[0].w < 0.5) {
        return ambient_diffuse(n);
    }
    let x = n.x;
    let y = n.y;
    let z = n.z;
    var c = o.sh[0].rgb * 0.282095;
    c = c + o.sh[1].rgb * (0.488603 * y);
    c = c + o.sh[2].rgb * (0.488603 * z);
    c = c + o.sh[3].rgb * (0.488603 * x);
    c = c + o.sh[4].rgb * (1.092548 * x * y);
    c = c + o.sh[5].rgb * (1.092548 * y * z);
    c = c + o.sh[6].rgb * (0.315392 * (3.0 * z * z - 1.0));
    c = c + o.sh[7].rgb * (1.092548 * x * z);
    c = c + o.sh[8].rgb * (0.546274 * (x * x - y * y));
    return max(c, vec3<f32>(0.0));
}

// Per-pixel global illumination's light at `world` (restir.wgsl): its four pixels round it
// (it's half the view's resolution), each by how near and how alike in depth (w 0: none).
fn per_pixel_gi(world: vec3<f32>) -> vec4<f32> {
    let size = ddgi_grid.origin.xy;
    let clip = frame.view_proj * vec4<f32>(world, 1.0);
    let uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    let depth = max(-(frame.view * vec4<f32>(world, 1.0)).z, 1e-4);
    let f = uv * size - 0.5;
    let base = floor(f);
    let t = f - base;
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var k = 0u; k < 4u; k++) {
        let o = vec2<f32>(f32(k & 1u), f32(k >> 1u));
        let at = clamp(base + o, vec2<f32>(0.0), size - 1.0);
        let i = GI_OUT_AT + (u32(at.y) * u32(size.x) + u32(at.x)) * 4u;
        let d = ddgi_data[i + 3u];
        if (d <= 0.0) {
            continue;
        }
        let b = mix(1.0 - t, t, o);
        let w = b.x * b.y * exp(-abs(d - depth) / (0.03 * depth + 0.02)) + 1e-5;
        sum += vec3<f32>(ddgi_data[i], ddgi_data[i + 1u], ddgi_data[i + 2u]) * w;
        weight += w;
    }
    if (weight < 1e-3) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(sum / weight, 1.0);
}

fn ambient_diffuse(n: vec3<f32>) -> vec3<f32> {
    let mode = u32(frame.ambient.x);
    var c: vec3<f32>;
    if (mode == 0u) {
        c = sky_irradiance(n);
    } else if (mode == 1u) {
        let y = n.y;
        if (y >= 0.0) {
            c = mix(frame.gradient_horizon.rgb, frame.gradient_top.rgb, y);
        } else {
            c = mix(frame.gradient_horizon.rgb, frame.gradient_bottom.rgb, -y);
        }
    } else {
        c = frame.ambient_color.rgb;
    }
    return c * frame.ambient.y;
}

fn parallax(p: GpuProbe, world: vec3<f32>, r: vec3<f32>) -> vec3<f32> {
    if (p.half_size.w < 0.5) {
        return r;
    }
    let lo = p.center.xyz - p.half_size.xyz;
    let hi = p.center.xyz + p.half_size.xyz;
    // A direction along a face (0 across it) meets that face's planes nowhere: a tiny step
    // instead of 0, so a surface lying on the box's side gives no 0 / 0.
    let rs = select(vec3<f32>(1e-6), r, abs(r) > vec3<f32>(1e-6));
    let a = (hi - world) / rs;
    let b = (lo - world) / rs;
    let far_ = max(a, b);
    let t = max(min(min(far_.x, far_.y), far_.z), 0.0);
    let d = world + r * t - p.center.xyz;
    return select(r, normalize(d), dot(d, d) > 1e-12);
}

// A light's contact shadows (its channel of the contact image), or 1 without them.
fn contact_shadow(l: GpuLight, frag: vec2<f32>) -> f32 {
    let c = i32(l.shadow.w);
    if (c < 0) {
        return 1.0;
    }
    let v = textureSampleLevel(contact_map, linear_clamp, frag * frame.viewport.zw, 0.0);
    return v[c];
}

fn ambient_specular(o: Object, world: vec3<f32>, r: vec3<f32>, roughness: f32) -> vec3<f32> {
    let env = probe_specular(o, world, r, roughness);
    let mirror = o.sh[1].w;
    if (mirror <= 0.0) {
        return env;
    }
    // A mirror: the reflection drawn of the view, where this pixel is on screen (flipped
    // back), giving way to the probes' as it gets rough.
    let clip = frame.view_proj * vec4<f32>(world, 1.0);
    var uv = clip.xy / clip.w * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    uv.x = 1.0 - uv.x;
    let seen = textureSampleLevel(planar_map, linear_clamp, uv, 0.0).rgb * mirror;
    return mix(seen, env, saturate(roughness * 1.5));
}

fn probe_specular(o: Object, world: vec3<f32>, r: vec3<f32>, roughness: f32) -> vec3<f32> {
    let lod = roughness * (frame.ambient.w - 1.0);
    let env = textureSampleLevel(specular_map, linear_clamp, r, lod).rgb * frame.ambient.z;
    let a = i32(o.probes.x);
    if (a < 0) {
        return env;
    }
    let pa = probes[a];
    let ca = textureSampleLevel(probe_maps, linear_clamp, parallax(pa, world, r), a, lod).rgb * pa.center.w;
    let b = i32(o.probes.y);
    if (b < 0) {
        return mix(env, ca, saturate(1.0 - o.probes.z));
    }
    let pb = probes[b];
    let cb = textureSampleLevel(probe_maps, linear_clamp, parallax(pb, world, r), b, lod).rgb * pb.center.w;
    return mix(ca, cb, o.probes.z);
}

fn apply_fog(c: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let mode = u32(frame.fog.x);
    if (mode == 0u) {
        return c;
    }
    // How far: from the eye, or (an orthographic camera's rays all alike) along the view.
    var d = length(world - frame.eye.xyz);
    if (frame.eye.w > 0.5) {
        d = max(dot(world - frame.eye.xyz, frame.forward.xyz), 0.0);
    }
    var f: f32;
    if (mode == 1u) {
        f = saturate((d - frame.fog.z) / max(frame.fog.w - frame.fog.z, 1e-3));
    } else if (mode == 2u) {
        f = 1.0 - exp(-frame.fog.y * d);
    } else {
        let x = frame.fog.y * d;
        f = 1.0 - exp(-x * x);
    }
    return mix(c, frame.fog_color.rgb, f);
}

struct Shaded {
    color: vec3<f32>,
    alpha: f32,
    // The share of the environment's reflection in the colour, for screen-space reflections
    // to replace: its weight and what was added.
    spec_weight: vec3<f32>,
    env_spec: vec3<f32>,
    roughness: f32,
    // Screen-space subsurface: the diffuse light to spread (rgb) and how far (a; 0: none),
    // and the colour it takes.
    scatter: vec4<f32>,
    profile: vec3<f32>,
};

fn shade(in: VsOut, front: bool) -> Shaded {
    let o = objects[in.instance];
    let si = surface_input(in, front);
    let m = material_surface(si);
    let c = m.color;
    let n = m.normal;
    let sp = vec3<f32>(m.metallic, m.occlusion, m.smoothness);
    var em = m.emission;
    clip_alpha(c.a);
    var out: Shaded;
    out.alpha = c.a;
    out.spec_weight = vec3<f32>(0.0);
    out.env_spec = vec3<f32>(0.0);
    out.roughness = 1.0;
    // Debug views: one part of what makes the colour (shown as it is: no post-processing).
    let debug = u32(frame.debug.x);
    let shown = vec3<f32>(2.2);
    if (debug == 1u) {
        out.color = c.rgb;
        return out;
    }
    if (debug == 2u) {
        out.color = pow(n * 0.5 + 0.5, shown);
        return out;
    }
    if (debug == 5u) {
        out.color = pow(vec3<f32>(clamp(1.0 - sp.z, 0.0, 1.0)), shown);
        return out;
    }
    if (debug == 6u) {
        out.color = pow(vec3<f32>(sp.x), shown);
        return out;
    }
    // Lighting only: grey, not metal, not glowing.
    var base = c.rgb;
    var metal = sp.x;
    if (debug == 3u) {
        base = vec3<f32>(0.6);
        metal = 0.0;
        em = vec3<f32>(0.0);
    }
    if (has_flag(4u)) {
        out.color = apply_fog(c.rgb + em, in.world);
        return out;
    }
    var s: Lit;
    s.world = in.world;
    s.n = n;
    s.v = si.view_dir;
    let metallic = metal;
    s.color = base;
    s.metallic = metallic;
    s.smoothness = sp.z;
    // Transmission takes the place of the diffuse light (not a metal's).
    let through = m.layers.transmission.x * (1.0 - metallic);
    s.albedo = base * (1.0 - metallic) * (1.0 - through);
    // Specular (and the index of refraction) set the non-metal part's reflectance.
    var f0 = vec3<f32>(0.04);
    var f90 = 1.0;
    if (has_flag(16384u | 32768u)) {
        f0 = m.layers.specular.rgb;
        f90 = m.layers.specular.w;
    }
    s.f0 = mix(f0, base, metallic);
    s.f90 = mix(f90, 1.0, metallic);
    s.roughness = clamp(1.0 - sp.z, 0.03, 1.0);
    s.alpha = s.roughness * s.roughness;
    s.subsurface = m.subsurface;
    s.thickness = m.thickness;
    s.coat = m.layers.clearcoat;
    s.coat_n = m.layers.coat_normal;
    s.sheen = m.layers.sheen;
    s.aniso = m.layers.anisotropy;
    let frag = in.clip.xy;
    let view_z = (frame.view * vec4<f32>(in.world, 1.0)).z;
    let receive = o.probes.w > 0.5;
    let highlights = has_flag(1u);
    var ao = 1.0;
    // The screen's ambient occlusion is the opaque world's: a blended surface (transparent,
    // fade, additive) writes no depth, so what it holds is the AO of what's behind it.
    if (frame.grid.w > 0.5 && !has_flag(16u | 32u | 128u | 16384u)) {
        ao = textureSampleLevel(ao_map, linear_clamp, frag * frame.viewport.zw, 0.0).r;
    }
    let occlusion = sp.y * ao;
    if (debug == 4u) {
        out.color = pow(vec3<f32>(occlusion), shown);
        return out;
    }

    var color = vec3<f32>(0.0);
    // Screen-space subsurface: the diffuse light apart, to be spread.
    let split = frame.debug.y > 0.5 && s.subsurface.w > 0.0;
    var scatter = vec3<f32>(0.0);
    let layers = (objects[in.instance].extra.w >> 8u) & 255u;
    // Directional lights.
    let dirs = u32(frame.counts.x);
    for (var i = 0u; i < dirs; i++) {
        let l = lights[i];
        if (!light_layered(l, layers)) {
            continue;
        }
        var sh = 1.0;
        if (receive) {
            sh = light_shadow(l, in.world, n, view_z, frag) * contact_shadow(l, frag);
        }
        let lc = l.color.rgb * beam_cookie(l, in.world);
        if (split) {
            let p = subsurface_parts(s, -l.direction.xyz, lc, sh, highlights, 0.3);
            scatter += p.diffuse;
            color += p.rest;
        } else {
            color = color + material_light(s, si, -l.direction.xyz, lc, sh, 0u, highlights);
        }
    }
    // Point and spot lights in this pixel's cluster.
    let range = cluster_ranges[cluster_index(frag, view_z)];
    for (var k = 0u; k < range.y; k++) {
        let l = lights[cluster_items[range.x + k]];
        if (!light_layered(l, layers)) {
            continue;
        }
        let lk = u32(l.direction.w);
        if (lk >= 3u && lk <= 5u) {
            var ash = 1.0;
            if (receive) {
                ash = light_shadow(l, in.world, n, view_z, frag) * contact_shadow(l, frag);
            }
            var a: SubsurfaceParts;
            if (lk == 5u) {
                a = tube_light(s, si, l, in.world, highlights, ash, split);
            } else {
                a = area_light(s, si, l, in.world, highlights, ash, split);
            }
            scatter += a.diffuse;
            color += a.rest;
            continue;
        }
        let to = l.position.xyz - in.world;
        let dist = length(to);
        var ld = to / max(dist, 1e-4);
        var att = attenuation(dist, l.position.w);
        if (lk == 2u) {
            let cd = dot(-ld, normalize(l.direction.xyz));
            att = att * smoothstep(l.params.x, l.color.w, cd);
        } else if (lk >= 6u) {
            let box_light = shaped_beam(l, in.world);
            att = select(att, 1.0, lk == 7u) * box_light;
            if (lk == 7u) {
                ld = -normalize(l.direction.xyz);
            }
        }
        if (att <= 0.0) {
            continue;
        }
        var sh = 1.0;
        if (receive) {
            sh = light_shadow(l, in.world, n, view_z, frag) * contact_shadow(l, frag);
        }
        var lc = l.color.rgb * att;
        if (lk == 2u || lk >= 6u) {
            lc = lc * beam_cookie(l, in.world);
        }
        if (split) {
            let p = subsurface_parts(s, ld, lc, sh, highlights, 0.3);
            scatter += p.diffuse;
            color += p.rest;
        } else {
            color = color + material_light(s, si, ld, lc, sh, u32(l.direction.w), highlights);
        }
    }
    // Ambient: the shader's own, or Standard's.
    let nov = max(dot(s.n, s.v), 1e-4);
    let ab = env_brdf_ab(s.roughness, nov);
    let brdf = s.f0 * ab.x + s.f90 * ab.y;
    let ambient = object_ambient(o, n, in.uv1, in.world);
    // What the layers over the base leave of its light: a sheen's own reflection taken out,
    // and a clearcoat's.
    var keep = 1.0;
    var coat_f = 0.0;
    if (any(s.sheen.rgb > vec3<f32>(0.0))) {
        keep = sheen_keep(s, nov);
    }
    if (s.coat.x > 0.0) {
        coat_f = coat_fresnel(max(dot(s.coat_n, s.v), 1e-4)) * s.coat.x;
        keep = keep * (1.0 - coat_f);
    }
    if (material_has_ambient()) {
        let env = ambient_specular(o, in.world, reflect(-s.v, n), s.roughness);
        color = color + material_ambient(s, si, occlusion, ambient, env);
    } else if (split) {
        scatter += ambient * s.albedo * occlusion * keep;
    } else {
        color = color + ambient * s.albedo * occlusion * keep;
    }
    out.roughness = s.roughness;
    if (!material_has_ambient() && has_flag(2u)) {
        var r = reflect(-s.v, n);
        if (s.aniso.w > 0.0) {
            r = aniso_reflection(s);
        }
        // Specular occlusion from the ambient occlusion (cheap, after Lagarde).
        let spec_occ = saturate(pow(nov + occlusion, exp2(-16.0 * s.roughness - 1.0)) - 1.0 + occlusion);
        let env = ambient_specular(o, in.world, r, s.roughness);
        out.spec_weight = brdf * spec_occ * keep;
        out.env_spec = env;
        color = color + env * out.spec_weight;
        if (s.coat.x > 0.0) {
            // The coat's reflection is the one screen-space and traced reflections replace
            // (sharp, on top); the base's stays the probes'.
            let cnov = max(dot(s.coat_n, s.v), 1e-4);
            let coat_occ = saturate(pow(cnov + occlusion, exp2(-16.0 * s.coat.y - 1.0)) - 1.0 + occlusion);
            let coat_env = ambient_specular(o, in.world, reflect(-s.v, s.coat_n), s.coat.y);
            out.spec_weight = vec3<f32>(env_brdf(vec3<f32>(0.04), s.coat.y, cnov).x * s.coat.x * coat_occ);
            out.env_spec = coat_env;
            out.roughness = s.coat.y;
            color = color + coat_env * out.spec_weight;
        }
    }
    // A sheen's light from the surroundings: as diffuse light, brighter at grazing angles.
    if (any(s.sheen.rgb > vec3<f32>(0.0))) {
        color = color + s.sheen.rgb * sheen_albedo(nov, s.sheen.w) * ambient * occlusion * (1.0 - coat_f);
    }
    // Transmission: the scene behind, through it, tinted by its colour, less what it reflects.
    if (through > 0.0) {
        let behind = transmitted(s, m.layers, o, in.world);
        color = color + behind * base * through * (vec3<f32>(1.0) - brdf) * keep;
    }
    color = color + em;
    out.color = apply_fog(color, in.world);
    if (split) {
        out.scatter = vec4<f32>(scatter, s.subsurface.w);
        out.profile = s.subsurface.rgb;
    }
    return out;
}

@fragment
fn fs_opaque(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let s = shade(in, front);
    return vec4<f32>(s.color, 1.0);
}

struct OpaqueSsrOut {
    @location(0) color: vec4<f32>,
    @location(1) weight: vec4<f32>,
    @location(2) env: vec4<f32>,
};

@fragment
fn fs_opaque_ssr(in: VsOut, @builtin(front_facing) front: bool) -> OpaqueSsrOut {
    let s = shade(in, front);
    var out: OpaqueSsrOut;
    out.color = vec4<f32>(s.color, 1.0);
    out.weight = vec4<f32>(s.spec_weight, s.roughness);
    out.env = vec4<f32>(s.env_spec, 1.0);
    return out;
}

struct OpaqueSssOut {
    @location(0) color: vec4<f32>,
    @location(1) light: vec4<f32>,
    @location(2) profile: vec4<f32>,
};

@fragment
fn fs_opaque_sss(in: VsOut, @builtin(front_facing) front: bool) -> OpaqueSssOut {
    let s = shade(in, front);
    var out: OpaqueSssOut;
    out.color = vec4<f32>(s.color, 1.0);
    out.light = s.scatter;
    out.profile = vec4<f32>(s.profile, 1.0);
    return out;
}

struct OpaqueSsrSssOut {
    @location(0) color: vec4<f32>,
    @location(1) weight: vec4<f32>,
    @location(2) env: vec4<f32>,
    @location(3) light: vec4<f32>,
    @location(4) profile: vec4<f32>,
};

@fragment
fn fs_opaque_ssr_sss(in: VsOut, @builtin(front_facing) front: bool) -> OpaqueSsrSssOut {
    let s = shade(in, front);
    var out: OpaqueSsrSssOut;
    out.color = vec4<f32>(s.color, 1.0);
    out.weight = vec4<f32>(s.spec_weight, s.roughness);
    out.env = vec4<f32>(s.env_spec, 1.0);
    out.light = s.scatter;
    out.profile = vec4<f32>(s.profile, 1.0);
    return out;
}

// Transparent: premultiplied; reflections stay at full strength (glass), unless the
// material fades (everything goes with alpha).
@fragment
fn fs_transparent(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return transparent_color(in, front);
}

// Order-independent transparency: each surface's premultiplied colour and opacity added up,
// weighted by its opacity and nearness (McGuire and Bavoil's weights), and what's behind
// kept by the product of what lets through (see oit.rs).
struct OitOut {
    @location(0) accum: vec4<f32>,
    @location(1) reveal: vec4<f32>,
};

@fragment
fn fs_transparent_oit(in: VsOut, @builtin(front_facing) front: bool) -> OitOut {
    let c = transparent_color(in, front);
    let d = distance(in.world, frame.eye.xyz);
    let near = clamp(10.0 / (1e-5 + pow(d / 5.0, 2.0) + pow(d / 200.0, 6.0)), 1e-2, 3e3);
    // Weighted, a bright highlight or a glow near the eye would pass a half float's
    // 65504 (not a number once composited): its weight kept to what fits several layers.
    let bright = max(max(c.r, c.g), max(c.b, 1.0));
    let w = min(max(c.a, 1e-3) * near, 8192.0 / bright);
    var out: OitOut;
    out.accum = vec4<f32>(c.rgb * w, c.a * w);
    out.reveal = vec4<f32>(c.a);
    return out;
}

fn transparent_color(in: VsOut, front: bool) -> vec4<f32> {
    let s = shade(in, front);
    // Additive: its colour by its opacity, over what's there (the blend's premultiplied:
    // alpha 0 keeps all of what's behind).
    if (has_flag(128u)) {
        return vec4<f32>(s.color * s.alpha, 0.0);
    }
    // Transmissive: what's behind is in its colour already (opaque, unless its surface fades
    // or is transparent).
    if (has_flag(16384u)) {
        let a = select(1.0, s.alpha, has_flag(16u | 32u));
        return vec4<f32>(s.color * a, a);
    }
    if (has_flag(32u)) {
        return vec4<f32>(s.color * s.alpha, s.alpha);
    }
    let reflection = s.env_spec * s.spec_weight;
    return vec4<f32>((s.color - reflection) * s.alpha + reflection, s.alpha);
}

// ---- Picking: the id of what's under each pixel. ----

@fragment
fn fs_pick(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) u32 {
    clip_alpha(material_alpha(surface_input(in, front)));
    return objects[in.instance].extra.x;
}
