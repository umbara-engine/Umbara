// What particles' simulation (`particles.wgsl`) and drawing (`particle_draw.wgsl`) share.
//
// Particles on the GPU: born (`cs_emit`: from the emitter's shape, or where a parent's
// particle asked: sub-emitters), moved (`cs_update`: gravity, drag, noise, collisions with
// what's on screen, trails, deaths), drawn (billboards, stretched along their way, meshes,
// trails). A system's particles live in a ring of slots; a slot whose `life` is 0 is free.

struct Params {
    world: mat4x4<f32>,
    inv_world: mat4x4<f32>,
    // What collisions are tested against: the view's (unjittered) projection and its inverse.
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    // x: born by the emitter this frame, y: the first one's number (for its randoms), z: slots
    // (the most alive), w: the system's seed.
    counts: vec4<u32>,
    // x: flags (see FLAG_*), y: shape, z: render (0 billboard, 1 stretched, 2 mesh), w:
    // particles a sub-emitter gives.
    modes: vec4<u32>,
    // x: seconds on, y: seconds since it started, z: frame.
    time: vec4<f32>,
    // Radius, cone angle (radians), stretch, -.
    shape: vec4<f32>,
    box_size: vec4<f32>,
    // Lifetime min and max, speed min and max.
    lifetime_speed: vec4<f32>,
    // Size min and max, spin min and max (radians a second).
    size_spin: vec4<f32>,
    // xyz: gravity (in the particles' space), w: drag.
    gravity: vec4<f32>,
    // Strength, frequency, scroll speed.
    noise: vec4<f32>,
    // Bounce, speed kept, lifetime lost, thickness.
    collision: vec4<f32>,
    // Columns, rows, frames a second.
    sheet: vec4<f32>,
    // Points, seconds, width (a share of the size).
    trail: vec4<f32>,
    // The depth image: width, height, 1/width, 1/height.
    screen: vec4<f32>,
    // Colour (rgb, linear, times intensity) and opacity over a particle's life.
    colors: array<vec4<f32>, 16>,
    // Size (a share of its first) over its life.
    sizes: array<vec4<f32>, 4>,
    // Scripts' emissions with parameters.
    emissions: array<Emission, 16>,
}

// Particles a script emitted with parameters: x the first's number, y how many, z what's set
// (1 position, 2 velocity, 4 colour, 8 size, 16 lifetime); where they start and how they go
// (the world's), their colour (multiplying the system's), x size and y lifetime.
struct Emission {
    head: vec4<u32>,
    pos: vec4<f32>,
    vel: vec4<f32>,
    color: vec4<f32>,
    extra: vec4<f32>,
}

// A particle's own colour (a script's emission's), multiplying the system's: kept in its
// `pad0` as four bytes (0: none, white).
fn tint_of(p: Particle) -> vec4<f32> {
    let u = bitcast<u32>(p.pad0);
    if (u == 0u) {
        return vec4<f32>(1.0);
    }
    return unpack4x8unorm(u);
}

const FLAG_WORLD: u32 = 1u;
const FLAG_NOISE: u32 = 2u;
const FLAG_COLLIDE: u32 = 4u;
const FLAG_TRAILS: u32 = 8u;
const FLAG_SUB_DEATH: u32 = 16u;
const FLAG_SUB_COLLIDE: u32 = 32u;
const FLAG_KILL: u32 = 64u;
const FLAG_SHEET_RANDOM: u32 = 128u;
const FLAG_SHEET_FPS: u32 = 256u;
const FLAG_CHILD: u32 = 512u;
const FLAG_SHEET: u32 = 1024u;

const MAX_REQUESTS: u32 = 256u;

struct Particle {
    pos: vec3<f32>,
    age: f32,
    vel: vec3<f32>,
    // Seconds it lives (0: a free slot).
    life: f32,
    size: f32,
    rot: f32,
    spin: f32,
    seed: u32,
    // Seconds since its trail last took a point; its texture sheet's first frame.
    trail_t: f32,
    sheet0: f32,
    pad0: f32,
    pad1: f32,
}


@group(0) @binding(0) var<uniform> params: Params;

// PCG: the same numbers as the CPU's (`umbara_scene::particles::hash`).
fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn rand(h: u32, k: u32) -> f32 {
    return f32(pcg(h + k * 0x9e3779b9u) >> 8u) / 16777216.0;
}

fn between(a: f32, b: f32, t: f32) -> f32 {
    return a + (b - a) * t;
}

fn has(flag: u32) -> bool {
    return (params.modes.x & flag) != 0u;
}

