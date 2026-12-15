// The built-in Standard and Unlit shaders: at most five textures (base, mask, normal,
// emission and layers maps) and the material's numbers.

@group(2) @binding(1) var t_base: texture_2d<f32>;
@group(2) @binding(2) var t_mask: texture_2d<f32>;
@group(2) @binding(3) var t_normal: texture_2d<f32>;
@group(2) @binding(4) var t_emission: texture_2d<f32>;
@group(2) @binding(5) var s_material: sampler;
// R clearcoat, G clearcoat smoothness, B transmission, A thickness: each times its setting.
@group(2) @binding(6) var t_layers: texture_2d<f32>;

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
    if (has_flag(2048u | 4096u | 8192u | 16384u | 32768u)) {
        m.layers = surface_layers(si, m.normal);
    }
    return m;
}

// The layers its flags turn on, at a point whose shading normal is `n`.
fn surface_layers(si: SurfaceInput, n: vec3<f32>) -> MatLayers {
    var l: MatLayers;
    var map = vec4<f32>(1.0);
    if (has_map(16u)) {
        map = textureSample(t_layers, s_material, si.uv);
    }
    if (has_flag(2048u)) {
        let smooth_ = (1.0 - material.clearcoat.y) * map.g;
        l.clearcoat = vec2<f32>(material.clearcoat.x * map.r, clamp(1.0 - smooth_, 0.03, 1.0));
        l.coat_normal = si.normal;
    }
    if (has_flag(4096u)) {
        l.sheen = material.sheen;
    }
    if (has_flag(8192u)) {
        // The tangent along the surface, turned towards the bitangent.
        var t = si.tangent.xyz - n * dot(n, si.tangent.xyz);
        if (dot(t, t) < 1.0e-12) {
            let other = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.9);
            t = cross(n, other);
        }
        t = normalize(t);
        let b = cross(n, t) * select(1.0, -1.0, si.tangent.w < 0.0);
        let dir = t * material.anisotropy.y + b * material.anisotropy.z;
        l.anisotropy = vec4<f32>(dir, material.anisotropy.x);
    }
    let ior = max(material.transmission.y, 1.0);
    if (has_flag(16384u)) {
        l.transmission = vec4<f32>(
            material.transmission.x * map.b,
            ior,
            material.transmission.z * map.a,
            material.transmission.w,
        );
        l.attenuation = material.attenuation.rgb;
    }
    if (has_flag(16384u | 32768u)) {
        // KHR_materials_specular: the index of refraction's reflectance, tinted and scaled.
        let r = (ior - 1.0) / (ior + 1.0);
        let f0 = min(vec3<f32>(r * r) * material.specular.rgb, vec3<f32>(1.0));
        l.specular = vec4<f32>(f0 * material.specular.w, material.specular.w);
    }
    return l;
}

// Standard doesn't move vertices.
fn material_vertex(v: VertexInput) -> Vertex {
    return vertex_of(v);
}

// Just the alpha (shadows and picking cut holes with it).
fn material_alpha(si: SurfaceInput) -> f32 {
    return base_color(si.uv, vertex_tint(si)).a;
}
