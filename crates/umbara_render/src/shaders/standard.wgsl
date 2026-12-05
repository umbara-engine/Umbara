// The built-in Standard and Unlit shaders: at most four textures (base, mask, normal and
// emission maps) and the material's numbers.

@group(2) @binding(1) var t_base: texture_2d<f32>;
@group(2) @binding(2) var t_mask: texture_2d<f32>;
@group(2) @binding(3) var t_normal: texture_2d<f32>;
@group(2) @binding(4) var t_emission: texture_2d<f32>;
@group(2) @binding(5) var s_material: sampler;

fn has_map(bit: u32) -> bool {
    return (material.flags.x & bit) != 0u;
}

// Base colour × tint, alpha included.
fn base_color(uv: vec2<f32>, tint: vec4<f32>) -> vec4<f32> {
    var c = material.base_color * tint;
    if (has_map(1u)) {
        c = c * textureSample(t_base, s_material, uv);
    }
    return c;
}

// x metallic, y occlusion, z smoothness.
fn surface_params(uv: vec2<f32>) -> vec3<f32> {
    var metallic = material.surface.x;
    var occlusion = 1.0;
    var smooth_ = material.surface.y;
    if (has_map(2u)) {
        let m = textureSample(t_mask, s_material, uv);
        metallic = metallic * m.r;
        occlusion = mix(1.0, m.g, material.surface.z);
        smooth_ = smooth_ * m.a;
    }
    return vec3<f32>(metallic, occlusion, smooth_);
}

// The shading normal: the mesh's (`n`, facing the side drawn), bent by the normal map.
fn surface_normal(uv: vec2<f32>, n: vec3<f32>, t: vec4<f32>) -> vec3<f32> {
    if (!has_map(4u)) {
        return n;
    }
    var tn: vec3<f32>;
    let s = textureSample(t_normal, s_material, uv);
    if (has_flag(64u)) {
        let xy = (s.rg * 2.0 - 1.0) * material.emission.w;
        tn = vec3<f32>(xy, sqrt(saturate(1.0 - dot(xy, xy))));
    } else {
        let xyz = s.rgb * 2.0 - 1.0;
        tn = vec3<f32>(xyz.xy * material.emission.w, xyz.z);
    }
    return tangent_to_world(tn, n, t);
}

fn emission(uv: vec2<f32>) -> vec3<f32> {
    var e = material.emission.rgb;
    if (has_map(8u)) {
        e = e * textureSample(t_emission, s_material, uv).rgb;
    }
    return e;
}

// The renderer's colour times the mesh's vertex colour (unless the material leaves them out).
fn vertex_tint(si: SurfaceInput) -> vec4<f32> {
    if (has_flag(256u)) {
        return si.tint;
    }
    return si.tint * si.color;
}

fn material_surface(si: SurfaceInput) -> MatSurface {
    let sp = surface_params(si.uv);
    var m: MatSurface;
    m.color = base_color(si.uv, vertex_tint(si));
    m.normal = surface_normal(si.uv, si.normal, si.tangent);
    m.metallic = sp.x;
    m.occlusion = sp.y;
    m.smoothness = sp.z;
    m.emission = emission(si.uv);
    if (has_flag(1024u)) {
        // A ribbon's own material: it glows in the ribbon's colours.
        m.emission = m.emission * si.color.rgb;
    }
    if (has_flag(512u)) {
        m.subsurface = material.subsurface;
        m.thickness = material.thickness.x;
    }
    return m;
}

// Standard doesn't move vertices.
fn material_vertex(v: VertexInput) -> Vertex {
    return vertex_of(v);
}

// Just the alpha (shadows and picking cut holes with it).
fn material_alpha(si: SurfaceInput) -> f32 {
    return base_color(si.uv, vertex_tint(si)).a;
}
