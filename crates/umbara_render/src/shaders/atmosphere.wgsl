// A planet's air, as light crosses it: what it scatters and absorbs at each height, and how
// the atmosphere's look-up tables are addressed (after Hillaire, "A Scalable and Production
// Ready Sky and Atmosphere Rendering Technique", 2020). Distances in kilometres.

const ATMO_PI: f32 = 3.14159265;
const GROUND_KM: f32 = 6360.0;
const TOP_KM: f32 = 6460.0;

struct AtmoParams {
    // x: air (1 is Earth's), y: haze (1 a clear day), z: Mie's anisotropy, w: unused.
    air: vec4<f32>,
    // rgb: the ground's albedo.
    ground: vec4<f32>,
    // xyz: towards the sun; w: the eye's height above the ground (km).
    sun: vec4<f32>,
    // rgb: the sun's light (colour × intensity); w: its disc's angular size (radians).
    sun_color: vec4<f32>,
    // Clouds: x coverage (0: none), y density, z base height (m), w thickness (m).
    clouds: vec4<f32>,
    // Clouds: xy wind offset (m), z time, w frame number.
    wind: vec4<f32>,
};

struct Medium {
    rayleigh: vec3<f32>,
    mie: f32,
    extinction: vec3<f32>,
};

// The air at `h` km up.
fn medium_at(h: f32, p: AtmoParams) -> Medium {
    let air = max(p.air.x, 0.0);
    let haze = max(p.air.y, 0.0);
    let rayleigh = vec3<f32>(5.802, 13.558, 33.1) * 1e-3 * exp(-max(h, 0.0) / 8.0) * air;
    let mie_density = exp(-max(h, 0.0) / 1.2) * haze;
    let mie = 3.996e-3 * mie_density;
    let mie_ext = 4.44e-3 * mie_density;
    let ozone = vec3<f32>(0.65, 1.881, 0.085) * 1e-3 * max(0.0, 1.0 - abs(h - 25.0) / 15.0) * air;
    var m: Medium;
    m.rayleigh = rayleigh;
    m.mie = mie;
    m.extinction = rayleigh + vec3<f32>(mie_ext) + ozone;
    return m;
}

fn rayleigh_phase(c: f32) -> f32 {
    return 3.0 / (16.0 * ATMO_PI) * (1.0 + c * c);
}

// Cornette-Shanks: Henyey-Greenstein, closer to real haze.
fn mie_phase(c: f32, g: f32) -> f32 {
    let k = 3.0 / (8.0 * ATMO_PI) * (1.0 - g * g) / (2.0 + g * g);
    return k * (1.0 + c * c) / pow(max(1.0 + g * g - 2.0 * g * c, 1e-4), 1.5);
}

// Where a ray from `o` along `d` leaves (far) or first meets (near) a sphere of radius `r`
// round the planet's centre: -1 when it doesn't.
fn sphere_far(o: vec3<f32>, d: vec3<f32>, r: f32) -> f32 {
    let b = dot(o, d);
    let c = dot(o, o) - r * r;
    let disc = b * b - c;
    if (disc < 0.0) {
        return -1.0;
    }
    return -b + sqrt(disc);
}

fn sphere_near(o: vec3<f32>, d: vec3<f32>, r: f32) -> f32 {
    let b = dot(o, d);
    let c = dot(o, o) - r * r;
    let disc = b * b - c;
    if (disc < 0.0) {
        return -1.0;
    }
    let t = -b - sqrt(disc);
    if (t < 0.0) {
        return -1.0;
    }
    return t;
}

// ---- The transmittance table: from a height (r) up a direction (mu, its cosine from the
// zenith) to the top of the air. ----

fn transmittance_uv(r: f32, mu: f32) -> vec2<f32> {
    let h = sqrt(TOP_KM * TOP_KM - GROUND_KM * GROUND_KM);
    let rho = sqrt(max(r * r - GROUND_KM * GROUND_KM, 0.0));
    let disc = r * r * (mu * mu - 1.0) + TOP_KM * TOP_KM;
    let d = max(0.0, -r * mu + sqrt(max(disc, 0.0)));
    let d_min = TOP_KM - r;
    let d_max = rho + h;
    return vec2<f32>((d - d_min) / max(d_max - d_min, 1e-4), rho / h);
}

fn transmittance_r_mu(uv: vec2<f32>) -> vec2<f32> {
    let h = sqrt(TOP_KM * TOP_KM - GROUND_KM * GROUND_KM);
    let rho = h * uv.y;
    let r = sqrt(rho * rho + GROUND_KM * GROUND_KM);
    let d_min = TOP_KM - r;
    let d_max = rho + h;
    let d = d_min + uv.x * (d_max - d_min);
    var mu = 1.0;
    if (d > 0.0) {
        mu = (h * h - rho * rho - d * d) / (2.0 * r * d);
    }
    return vec2<f32>(r, clamp(mu, -1.0, 1.0));
}

// ---- The multiple scattering table: by the sun's cosine from the zenith (x) and the
// height (y). ----

fn multi_uv(r: f32, mu_sun: f32) -> vec2<f32> {
    return vec2<f32>(
        clamp(mu_sun * 0.5 + 0.5, 0.0, 1.0),
        clamp((r - GROUND_KM) / (TOP_KM - GROUND_KM), 0.0, 1.0),
    );
}

// ---- The sky-view table: what the eye sees, by the angle from the sun round the horizon
// (x) and the height above or below it (y), most of its rows near the horizon. ----

fn sky_view_uv(r: f32, view_zenith_cos: f32, light_view_cos: f32, hits_ground: bool) -> vec2<f32> {
    let v_horizon = sqrt(max(r * r - GROUND_KM * GROUND_KM, 0.0));
    let beta = acos(clamp(v_horizon / r, -1.0, 1.0));
    let zenith_horizon = ATMO_PI - beta;
    let a = acos(clamp(view_zenith_cos, -1.0, 1.0));
    var v: f32;
    if (!hits_ground) {
        var c = a / zenith_horizon;
        c = 1.0 - sqrt(max(1.0 - c, 0.0));
        v = c * 0.5;
    } else {
        let c = (a - zenith_horizon) / max(beta, 1e-4);
        v = sqrt(max(c, 0.0)) * 0.5 + 0.5;
    }
    let u = sqrt(clamp(-light_view_cos * 0.5 + 0.5, 0.0, 1.0));
    return vec2<f32>(u, v);
}

// The view's cosine from the zenith and its cosine round from the sun, for a texel.
fn sky_view_angles(r: f32, uv: vec2<f32>) -> vec2<f32> {
    let v_horizon = sqrt(max(r * r - GROUND_KM * GROUND_KM, 0.0));
    let beta = acos(clamp(v_horizon / r, -1.0, 1.0));
    let zenith_horizon = ATMO_PI - beta;
    var view_zenith: f32;
    if (uv.y < 0.5) {
        var c = 1.0 - 2.0 * uv.y;
        c = 1.0 - c * c;
        view_zenith = zenith_horizon * c;
    } else {
        let c = uv.y * 2.0 - 1.0;
        view_zenith = zenith_horizon + beta * c * c;
    }
    let lc = uv.x * uv.x;
    return vec2<f32>(cos(view_zenith), -(lc * 2.0 - 1.0));
}

// The eye's distance from the planet's centre (km): never below the ground.
fn eye_radius(p: AtmoParams) -> f32 {
    return GROUND_KM + clamp(p.sun.w, 0.001, TOP_KM - GROUND_KM - 0.01);
}

// ---- Clouds: a layer of noise, its coverage from a larger, slower noise. ----

fn remap(v: f32, a: f32, b: f32, c: f32, d: f32) -> f32 {
    return c + (v - a) / max(b - a, 1e-4) * (d - c);
}

// Henyey-Greenstein.
fn hg(c: f32, g: f32) -> f32 {
    return (1.0 - g * g) / (4.0 * ATMO_PI * pow(max(1.0 + g * g - 2.0 * g * c, 1e-4), 1.5));
}
