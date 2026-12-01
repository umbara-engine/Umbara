// Particles' simulation: born and moved (see `particle_common.wgsl`).

struct State {
    head: atomic<u32>,
    requests: atomic<u32>,
    pad0: u32,
    pad1: u32,
}

@group(0) @binding(1) var<storage, read_write> particles: array<Particle>;
@group(0) @binding(2) var<storage, read_write> state: State;
@group(0) @binding(3) var<storage, read_write> requests: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> trails: array<vec4<f32>>;
@group(0) @binding(5) var depth_tex: texture_depth_2d;
@group(0) @binding(6) var<storage, read_write> child_requests: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read_write> child_state: State;

// A direction anywhere, evenly.
fn sphere_dir(h: u32, k: u32) -> vec3<f32> {
    let z = rand(h, k) * 2.0 - 1.0;
    let a = rand(h, k + 1u) * 6.2831853;
    let r = sqrt(max(1.0 - z * z, 0.0));
    return vec3<f32>(r * cos(a), r * sin(a), z);
}

// Where a new particle starts and the way it goes, in the system's space.
fn shape_sample(h: u32) -> array<vec3<f32>, 2> {
    let s = params.modes.y;
    var p = vec3<f32>(0.0);
    var d = sphere_dir(h, 10u);
    let radius = params.shape.x;
    if (s == 1u) {
        p = d * radius * pow(rand(h, 12u), 1.0 / 3.0);
    } else if (s == 2u) {
        d.y = abs(d.y);
        p = d * radius * pow(rand(h, 12u), 1.0 / 3.0);
    } else if (s == 3u) {
        let a = rand(h, 13u) * 6.2831853;
        let r = radius * sqrt(rand(h, 14u));
        let spread = params.shape.y * sqrt(rand(h, 15u));
        let around = vec3<f32>(cos(a), sin(a), 0.0);
        d = normalize(vec3<f32>(0.0, 0.0, -1.0) * cos(spread) + around * sin(spread));
        p = around * r;
    } else if (s == 4u) {
        let half = params.box_size.xyz * 0.5;
        p = (vec3<f32>(rand(h, 16u), rand(h, 17u), rand(h, 18u)) * 2.0 - 1.0) * half;
    }
    return array<vec3<f32>, 2>(p, d);
}

fn to_world(p: vec3<f32>) -> vec3<f32> {
    if (has(FLAG_WORLD)) {
        return p;
    }
    return (params.world * vec4<f32>(p, 1.0)).xyz;
}

fn from_world(p: vec3<f32>) -> vec3<f32> {
    if (has(FLAG_WORLD)) {
        return p;
    }
    return (params.inv_world * vec4<f32>(p, 1.0)).xyz;
}

@compute @workgroup_size(64)
fn cs_emit(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    let from_cpu = params.counts.x;
    let asked = min(atomicLoad(&state.requests), MAX_REQUESTS);
    if (i >= from_cpu + asked) {
        return;
    }
    let slots = max(params.counts.z, 1u);
    let slot = atomicAdd(&state.head, 1u) % slots;
    var h: u32;
    var pos: vec3<f32>;
    var dir: vec3<f32>;
    if (i < from_cpu) {
        // Its number in the system's births: the CPU counts it the same way.
        h = pcg(params.counts.w ^ pcg(params.counts.y + i));
        let pd = shape_sample(h);
        pos = pd[0];
        dir = pd[1];
        if (has(FLAG_WORLD)) {
            pos = (params.world * vec4<f32>(pos, 1.0)).xyz;
            dir = normalize((params.world * vec4<f32>(dir, 0.0)).xyz);
        }
    } else {
        // Where a parent's particle asked (in the world), going any way.
        let r = i - from_cpu;
        h = pcg(params.counts.w ^ pcg(0x51ed27u + r * 7919u + u32(params.time.z) * 104729u));
        pos = from_world(requests[r].xyz);
        dir = sphere_dir(h, 20u);
        if (!has(FLAG_WORLD)) {
            dir = normalize((params.inv_world * vec4<f32>(dir, 0.0)).xyz);
        }
    }
    var p: Particle;
    p.pos = pos;
    p.vel = dir * between(params.lifetime_speed.z, params.lifetime_speed.w, rand(h, 2u));
    p.age = 0.0;
    p.life = max(between(params.lifetime_speed.x, params.lifetime_speed.y, rand(h, 1u)), 1e-3);
    p.size = max(between(params.size_spin.x, params.size_spin.y, rand(h, 3u)), 0.0);
    p.spin = between(params.size_spin.z, params.size_spin.w, rand(h, 4u));
    p.rot = select(0.0, rand(h, 5u) * 6.2831853, params.size_spin.z != 0.0 || params.size_spin.w != 0.0);
    p.seed = h;
    p.trail_t = 0.0;
    let frames = max(params.sheet.x * params.sheet.y, 1.0);
    p.sheet0 = select(0.0, floor(rand(h, 6u) * frames), has(FLAG_SHEET_RANDOM));
    p.pad0 = 0.0;
    // A script's emission with parameters: what it sets over the system's.
    if (i < from_cpu) {
        let number = params.counts.y + i;
        for (var k = 0u; k < 16u; k++) {
            let e = params.emissions[k];
            if (e.head.y == 0u || number - e.head.x >= e.head.y) {
                continue;
            }
            let f = e.head.z;
            if ((f & 1u) != 0u) {
                p.pos = from_world(e.pos.xyz);
            }
            if ((f & 2u) != 0u) {
                var v = e.vel.xyz;
                if (!has(FLAG_WORLD)) {
                    v = (params.inv_world * vec4<f32>(v, 0.0)).xyz;
                }
                p.vel = v;
            }
            if ((f & 4u) != 0u) {
                p.pad0 = bitcast<f32>(max(pack4x8unorm(clamp(e.color, vec4<f32>(0.0), vec4<f32>(1.0))), 1u));
            }
            if ((f & 8u) != 0u) {
                p.size = max(e.extra.x, 0.0);
            }
            if ((f & 16u) != 0u) {
                p.life = max(e.extra.y, 1e-3);
            }
            break;
        }
    }
    particles[slot] = p;
    if (has(FLAG_TRAILS)) {
        let n = u32(params.trail.x);
        for (var k = 0u; k < n; k++) {
            trails[slot * n + k] = vec4<f32>(p.pos, 0.0);
        }
    }
}

// A divergence-free swirl (each component ignores its own axis), changing with time.
fn swirl(p: vec3<f32>, t: f32) -> vec3<f32> {
    let q = p * params.noise.y + vec3<f32>(t * params.noise.z);
    return vec3<f32>(
        sin(q.y * 1.7 + cos(q.z * 0.9)) + 0.5 * sin(q.z * 3.1 + 1.3),
        sin(q.z * 1.3 + cos(q.x * 1.1)) + 0.5 * sin(q.x * 2.9 + 0.7),
        sin(q.x * 1.5 + cos(q.y * 0.7)) + 0.5 * sin(q.y * 3.3 + 2.1),
    );
}

fn ask_child(world_pos: vec3<f32>) {
    let n = params.modes.w;
    for (var k = 0u; k < n; k++) {
        let at = atomicAdd(&child_state.requests, 1u);
        if (at >= MAX_REQUESTS) {
            return;
        }
        child_requests[at] = vec4<f32>(world_pos, 1.0);
    }
}

// A world point's place on screen: uv and depth (or nothing, off screen).
fn on_screen(w: vec3<f32>) -> vec3<f32> {
    let c = params.view_proj * vec4<f32>(w, 1.0);
    if (c.w <= 0.0) {
        return vec3<f32>(-1.0);
    }
    let n = c.xyz / c.w;
    return vec3<f32>(n.x * 0.5 + 0.5, 0.5 - n.y * 0.5, n.z);
}

fn world_at(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let n = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let w = params.inv_view_proj * n;
    return w.xyz / w.w;
}

fn depth_at(uv: vec2<f32>) -> f32 {
    let px = clamp(vec2<i32>(uv * params.screen.xy), vec2<i32>(0), vec2<i32>(params.screen.xy) - 1);
    return textureLoad(depth_tex, px, 0);
}

@compute @workgroup_size(64)
fn cs_update(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= arrayLength(&particles)) {
        return;
    }
    var p = particles[i];
    if (p.life <= 0.0) {
        return;
    }
    let dt = params.time.x;
    p.age = p.age + dt;
    if (p.age >= p.life) {
        if (has(FLAG_SUB_DEATH) && has(FLAG_CHILD)) {
            ask_child(to_world(p.pos));
        }
        p.life = 0.0;
        particles[i] = p;
        return;
    }
    var v = p.vel + params.gravity.xyz * dt;
    if (has(FLAG_NOISE)) {
        v = v + swirl(to_world(p.pos), params.time.y) * params.noise.x * dt;
    }
    v = v * max(1.0 - params.gravity.w * dt, 0.0);
    var pos = p.pos + v * dt;
    p.rot = p.rot + p.spin * dt;
    // Collisions with what the camera sees: behind a surface (by less than its thickness)
    // means it went through it.
    if (has(FLAG_COLLIDE)) {
        let w = to_world(pos);
        let s = on_screen(w);
        if (s.x > 0.0 && s.y > 0.0 && s.x < 1.0 && s.y < 1.0 && s.z > 0.0 && s.z < 1.0) {
            let d = depth_at(s.xy);
            if (d < 1.0 && s.z > d) {
                let surface = world_at(s.xy, d);
                let ahead = distance(to_world(p.pos), w);
                if (distance(surface, w) < params.collision.w + ahead) {
                    let e = params.screen.zw;
                    let a = world_at(s.xy + vec2<f32>(e.x, 0.0), depth_at(s.xy + vec2<f32>(e.x, 0.0)));
                    let b = world_at(s.xy + vec2<f32>(0.0, e.y), depth_at(s.xy + vec2<f32>(0.0, e.y)));
                    var n = normalize(cross(b - surface, a - surface));
                    let wv = select((params.world * vec4<f32>(v, 0.0)).xyz, v, has(FLAG_WORLD));
                    if (dot(n, wv) > 0.0) {
                        n = -n;
                    }
                    var bounced = reflect(wv, n);
                    let into = dot(bounced, n) * n;
                    bounced = into * params.collision.x + (bounced - into) * params.collision.y;
                    v = select((params.inv_world * vec4<f32>(bounced, 0.0)).xyz, bounced, has(FLAG_WORLD));
                    pos = from_world(surface + n * 0.01);
                    p.age = p.age + p.life * params.collision.z;
                    if (has(FLAG_SUB_COLLIDE) && has(FLAG_CHILD)) {
                        ask_child(surface);
                    }
                    if (has(FLAG_KILL)) {
                        p.age = p.life;
                    }
                }
            }
        }
    }
    p.pos = pos;
    p.vel = v;
    if (has(FLAG_TRAILS)) {
        let n = u32(params.trail.x);
        p.trail_t = p.trail_t + dt;
        let every = params.trail.y / f32(max(n, 2u) - 1u);
        if (p.trail_t >= every) {
            p.trail_t = 0.0;
            for (var k = n - 1u; k > 0u; k--) {
                trails[i * n + k] = trails[i * n + k - 1u];
            }
            trails[i * n] = vec4<f32>(pos, 0.0);
        }
    }
    particles[i] = p;
}
