// Particles drawn: quads facing the eye (or stretched along their way), meshes, or trails
// behind them; coloured, sized and framed (texture sheets) by how far through their life
// they are. Free slots are drawn as nothing.

struct Camera {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    // Where the sun's light goes (xyz) and its colour; the ambient light.
    sun_dir: vec4<f32>,
    sun_color: vec4<f32>,
    ambient: vec4<f32>,
}

@group(0) @binding(1) var<storage, read> particles: array<Particle>;
@group(0) @binding(2) var<storage, read> order: array<u32>;
@group(0) @binding(3) var<storage, read> trails: array<vec4<f32>>;
@group(0) @binding(4) var<uniform> camera: Camera;
@group(0) @binding(5) var tex: texture_2d<f32>;
@group(0) @binding(6) var tex_sampler: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) normal: vec3<f32>,
}

fn nothing() -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(0.0, 0.0, -2.0, 1.0);
    out.uv = vec2<f32>(0.0);
    out.color = vec4<f32>(0.0);
    out.normal = vec3<f32>(0.0, 1.0, 0.0);
    return out;
}

// Over a particle's life (`t` 0 to 1): from the baked tables, between their entries.
fn color_at(t: f32) -> vec4<f32> {
    let x = clamp(t, 0.0, 1.0) * 15.0;
    let i = u32(floor(x));
    let j = min(i + 1u, 15u);
    return mix(params.colors[i], params.colors[j], x - f32(i));
}

fn size_at(t: f32) -> f32 {
    let x = clamp(t, 0.0, 1.0) * 15.0;
    let i = u32(floor(x));
    let j = min(i + 1u, 15u);
    let a = params.sizes[i / 4u][i % 4u];
    let b = params.sizes[j / 4u][j % 4u];
    return mix(a, b, x - f32(i));
}

fn world_pos(p: vec3<f32>) -> vec3<f32> {
    if (has(FLAG_WORLD)) {
        return p;
    }
    return (params.world * vec4<f32>(p, 1.0)).xyz;
}

fn world_dir(v: vec3<f32>) -> vec3<f32> {
    if (has(FLAG_WORLD)) {
        return v;
    }
    return (params.world * vec4<f32>(v, 0.0)).xyz;
}

// The texture sheet's frame for a particle now, as a rectangle (xy offset, zw scale) of uv.
fn sheet_rect(p: Particle, t: f32) -> vec4<f32> {
    if (!has(FLAG_SHEET)) {
        return vec4<f32>(0.0, 0.0, 1.0, 1.0);
    }
    let cols = max(params.sheet.x, 1.0);
    let rows = max(params.sheet.y, 1.0);
    let frames = cols * rows;
    var f: f32;
    if (has(FLAG_SHEET_FPS)) {
        f = floor(p.age * params.sheet.z);
    } else {
        f = floor(clamp(t, 0.0, 0.9999) * frames);
    }
    f = (f + p.sheet0) % frames;
    let col = f % cols;
    let row = floor(f / cols);
    return vec4<f32>(col / cols, row / rows, 1.0 / cols, 1.0 / rows);
}

const CORNERS: array<vec2<f32>, 6> = array<vec2<f32>, 6>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(1.0, -1.0),
    vec2<f32>(1.0, 1.0),
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(1.0, 1.0),
    vec2<f32>(-1.0, 1.0),
);

@vertex
fn vs_billboard(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    let p = particles[order[ii]];
    if (p.life <= 0.0) {
        return nothing();
    }
    let t = p.age / p.life;
    let c = world_pos(p.pos);
    let to_eye = normalize(camera.eye.xyz - c);
    let half = p.size * size_at(t) * 0.5;
    let corner = CORNERS[vi];
    var right: vec3<f32>;
    var up: vec3<f32>;
    let v = world_dir(p.vel);
    let speed = length(v);
    if (params.modes.z == 1u && speed > 1e-3) {
        // Along its way, as long as its size and its speed's stretch.
        let along = v / speed;
        right = normalize(cross(along, to_eye)) * half;
        up = along * (half + speed * params.shape.z * 0.5);
    } else {
        var side = cross(vec3<f32>(0.0, 1.0, 0.0), to_eye);
        if (dot(side, side) < 1e-6) {
            side = vec3<f32>(1.0, 0.0, 0.0);
        }
        let r0 = normalize(side);
        let u0 = cross(to_eye, r0);
        let s = sin(p.rot);
        let co = cos(p.rot);
        right = (r0 * co + u0 * s) * half;
        up = (u0 * co - r0 * s) * half;
    }
    let w = c + right * corner.x + up * corner.y;
    var out: VsOut;
    out.clip = camera.view_proj * vec4<f32>(w, 1.0);
    let r = sheet_rect(p, t);
    out.uv = r.xy + vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5) * r.zw;
    out.color = color_at(t) * tint_of(p);
    out.normal = to_eye;
    return out;
}

// A trail: a ribbon through the points the particle left behind (the newest where it is),
// narrowing and fading to its end.
@vertex
fn vs_trail(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    let slot = order[ii];
    let p = particles[slot];
    let n = u32(params.trail.x);
    if (p.life <= 0.0 || n < 2u) {
        return nothing();
    }
    let t = p.age / p.life;
    let seg = vi / 6u;
    let corner = CORNERS[vi % 6u];
    // The segment's end this vertex is at (0 newer, 1 older) and its side.
    let k = min(seg + select(0u, 1u, corner.x > 0.0), n - 1u);
    var at: vec3<f32>;
    if (k == 0u) {
        at = world_pos(p.pos);
    } else {
        at = world_pos(trails[slot * n + k].xyz);
    }
    let next = world_pos(trails[slot * n + min(k + 1u, n - 1u)].xyz);
    let prev = select(world_pos(trails[slot * n + k - 1u].xyz), world_pos(p.pos), k <= 1u);
    var along = prev - next;
    if (dot(along, along) < 1e-10) {
        along = vec3<f32>(0.0, 1.0, 0.0);
    }
    let to_eye = normalize(camera.eye.xyz - at);
    var side = cross(normalize(along), to_eye);
    if (dot(side, side) < 1e-8) {
        side = vec3<f32>(1.0, 0.0, 0.0);
    }
    let f = f32(k) / f32(n - 1u);
    let half = p.size * size_at(t) * params.trail.z * 0.5 * (1.0 - f);
    let w = at + normalize(side) * half * corner.y;
    var out: VsOut;
    out.clip = camera.view_proj * vec4<f32>(w, 1.0);
    out.uv = vec2<f32>(f, 0.5 - corner.y * 0.5);
    var c = color_at(t) * tint_of(p);
    c.a = c.a * (1.0 - f);
    out.color = c;
    out.normal = to_eye;
    return out;
}

struct MeshIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
}

// A mesh per particle: as large as its size, turned by its rotation about an axis of its own.
@vertex
fn vs_mesh(v: MeshIn, @builtin(instance_index) ii: u32) -> VsOut {
    let p = particles[order[ii]];
    if (p.life <= 0.0) {
        return nothing();
    }
    let t = p.age / p.life;
    let axis = normalize(vec3<f32>(
        rand(p.seed, 30u) - 0.5,
        rand(p.seed, 31u) - 0.5 + 0.001,
        rand(p.seed, 32u) - 0.5,
    ));
    let s = sin(p.rot);
    let c = cos(p.rot);
    // Rodrigues: v turned by rot about axis.
    let pr = v.pos * c + cross(axis, v.pos) * s + axis * dot(axis, v.pos) * (1.0 - c);
    let nr = v.normal * c + cross(axis, v.normal) * s + axis * dot(axis, v.normal) * (1.0 - c);
    let size = p.size * size_at(t);
    let w = world_pos(p.pos) + world_dir(pr * size);
    var out: VsOut;
    out.clip = camera.view_proj * vec4<f32>(w, 1.0);
    out.uv = v.uv;
    out.color = color_at(t) * tint_of(p);
    out.normal = normalize(world_dir(nr));
    return out;
}

// Over what's behind: by opacity (premultiplied), or added.
@fragment
fn fs_particle(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(tex, tex_sampler, in.uv) * in.color;
    return vec4<f32>(c.rgb * c.a, c.a);
}

@fragment
fn fs_additive(in: VsOut) -> @location(0) vec4<f32> {
    let c = textureSample(tex, tex_sampler, in.uv) * in.color;
    return vec4<f32>(c.rgb * c.a, 0.0);
}

// Meshes: lit a little by the sun and the ambient light.
@fragment
fn fs_mesh(in: VsOut) -> @location(0) vec4<f32> {
    let base = textureSample(tex, tex_sampler, in.uv) * in.color;
    let lit = max(dot(normalize(in.normal), -camera.sun_dir.xyz), 0.0) * camera.sun_color.rgb
        + camera.ambient.rgb;
    return vec4<f32>(base.rgb * lit * base.a, base.a);
}
