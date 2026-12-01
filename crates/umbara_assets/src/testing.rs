//! Small models built in code, for tests (here and in the crates that use this one).
#![doc(hidden)]

/// Base64 (standard, padded), for test files with embedded data.
pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A glTF triangle with what the importer reads beyond the basics: vertex colours, a second
/// UV set, an unlit material with a texture transform and strong emission, a spot light and
/// a camera.
pub fn rich_gltf() -> String {
    let mut buf: Vec<u8> = Vec::new();
    let mut floats = |v: &[f32]| {
        for x in v {
            buf.extend_from_slice(&x.to_le_bytes());
        }
    };
    floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]); // 0: positions, 36
    floats(&[1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.5]); // 36: colours, 48
    floats(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0]); // 84: uv0, 24
    floats(&[0.5, 0.5, 0.25, 0.5, 0.5, 0.75]); // 108: uv1, 24
    for i in [0u16, 1, 2, 0] {
        buf.extend_from_slice(&i.to_le_bytes()); // 132: indices, 6 (+2)
    }
    let png = crate::pak::encode_png(&crate::ImageData {
        width: 1,
        height: 1,
        rgba: vec![255, 255, 255, 255],
        bc: None,
        hdr: Vec::new(),
    })
    .unwrap_or_default();
    format!(
        r#"{{"asset": {{"version": "2.0"}},
        "extensionsUsed": ["KHR_lights_punctual", "KHR_materials_unlit", "KHR_materials_emissive_strength", "KHR_texture_transform"],
        "extensions": {{"KHR_lights_punctual": {{"lights": [{{"type": "spot", "color": [1, 0, 0], "intensity": 54.35, "spot": {{"innerConeAngle": 0.2, "outerConeAngle": 0.4}}}}]}}}},
        "scene": 0, "scenes": [{{"nodes": [0, 1, 2]}}],
        "nodes": [
            {{"name": "Tri", "mesh": 0}},
            {{"name": "Lamp", "extensions": {{"KHR_lights_punctual": {{"light": 0}}}}}},
            {{"name": "Cam", "camera": 0}}
        ],
        "cameras": [{{"type": "perspective", "perspective": {{"yfov": 0.8, "znear": 0.1, "zfar": 50}}}}],
        "meshes": [{{"name": "Triangle", "primitives": [{{"attributes": {{"POSITION": 0, "COLOR_0": 1, "TEXCOORD_0": 2, "TEXCOORD_1": 3}}, "indices": 4, "material": 0}}]}}],
        "materials": [{{
            "pbrMetallicRoughness": {{"baseColorTexture": {{"index": 0, "extensions": {{"KHR_texture_transform": {{"offset": [0.5, 0.25], "scale": [2, 3]}}}}}}}},
            "emissiveFactor": [1, 0.5, 0],
            "doubleSided": true,
            "extensions": {{"KHR_materials_unlit": {{}}, "KHR_materials_emissive_strength": {{"emissiveStrength": 4}}}}
        }}],
        "textures": [{{"source": 0}}],
        "images": [{{"uri": "data:image/png;base64,{png}"}}],
        "buffers": [{{"byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}"}}],
        "bufferViews": [
            {{"buffer": 0, "byteOffset": 0, "byteLength": 36}},
            {{"buffer": 0, "byteOffset": 36, "byteLength": 48}},
            {{"buffer": 0, "byteOffset": 84, "byteLength": 24}},
            {{"buffer": 0, "byteOffset": 108, "byteLength": 24}},
            {{"buffer": 0, "byteOffset": 132, "byteLength": 6}}
        ],
        "accessors": [
            {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}},
            {{"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC4"}},
            {{"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC2"}},
            {{"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC2"}},
            {{"bufferView": 4, "componentType": 5123, "count": 3, "type": "SCALAR"}}
        ]}}"#,
        len = buf.len(),
        data = base64(&buf),
        png = base64(&png),
    )
}

/// A glTF strip skinned to two bones, "Root" at the origin and "Tip" a metre up, with one
/// animation ("Bend") turning Tip 90° about Z over a second. The strip's bottom two vertices
/// (y = 0) follow Root; the top two (y = 2, x = ±0.1) follow Tip.
pub fn skinned_gltf() -> String {
    let mut buf: Vec<u8> = Vec::new();
    let floats = |buf: &mut Vec<u8>, v: &[f32]| {
        for x in v {
            buf.extend_from_slice(&x.to_le_bytes());
        }
    };
    // 0: positions (4 × 12 = 48)
    floats(
        &mut buf,
        &[-0.1, 0.0, 0.0, 0.1, 0.0, 0.0, -0.1, 2.0, 0.0, 0.1, 2.0, 0.0],
    );
    // 48: joints (4 × 4 u8 = 16)
    buf.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
    // 64: weights (4 × 16 = 64)
    for _ in 0..4 {
        floats(&mut buf, &[1.0, 0.0, 0.0, 0.0]);
    }
    // 128: indices (6 × 2 = 12)
    for i in [0u16, 1, 2, 1, 3, 2] {
        buf.extend_from_slice(&i.to_le_bytes());
    }
    // 140: inverse binds (2 × 64 = 128): identity, and a metre down.
    floats(&mut buf, &glam::Mat4::IDENTITY.to_cols_array());
    floats(
        &mut buf,
        &glam::Mat4::from_translation(glam::Vec3::new(0.0, -1.0, 0.0)).to_cols_array(),
    );
    // 268: times (2 × 4 = 8)
    floats(&mut buf, &[0.0, 1.0]);
    // 276: rotations (2 × 16 = 32)
    let q = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    floats(&mut buf, &[0.0, 0.0, 0.0, 1.0, q.x, q.y, q.z, q.w]);
    format!(
        r#"{{"asset": {{"version": "2.0"}},
        "scene": 0, "scenes": [{{"nodes": [0, 1]}}],
        "nodes": [
            {{"name": "Strip", "mesh": 0, "skin": 0}},
            {{"name": "Root", "children": [2]}},
            {{"name": "Tip", "translation": [0, 1, 0]}}
        ],
        "skins": [{{"name": "Rig", "joints": [1, 2], "inverseBindMatrices": 4}}],
        "meshes": [{{"name": "Strip", "primitives": [{{"attributes": {{"POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2}}, "indices": 3}}]}}],
        "animations": [{{"name": "Bend",
            "channels": [{{"sampler": 0, "target": {{"node": 2, "path": "rotation"}}}}],
            "samplers": [{{"input": 5, "output": 6, "interpolation": "LINEAR"}}]}}],
        "buffers": [{{"byteLength": {len}, "uri": "data:application/octet-stream;base64,{data}"}}],
        "bufferViews": [
            {{"buffer": 0, "byteOffset": 0, "byteLength": 48}},
            {{"buffer": 0, "byteOffset": 48, "byteLength": 16}},
            {{"buffer": 0, "byteOffset": 64, "byteLength": 64}},
            {{"buffer": 0, "byteOffset": 128, "byteLength": 12}},
            {{"buffer": 0, "byteOffset": 140, "byteLength": 128}},
            {{"buffer": 0, "byteOffset": 268, "byteLength": 8}},
            {{"buffer": 0, "byteOffset": 276, "byteLength": 32}}
        ],
        "accessors": [
            {{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [-0.1, 0, 0], "max": [0.1, 2, 0]}},
            {{"bufferView": 1, "componentType": 5121, "count": 4, "type": "VEC4"}},
            {{"bufferView": 2, "componentType": 5126, "count": 4, "type": "VEC4"}},
            {{"bufferView": 3, "componentType": 5123, "count": 6, "type": "SCALAR"}},
            {{"bufferView": 4, "componentType": 5126, "count": 2, "type": "MAT4"}},
            {{"bufferView": 5, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]}},
            {{"bufferView": 6, "componentType": 5126, "count": 2, "type": "VEC4"}}
        ]}}"#,
        len = buf.len(),
        data = base64(&buf),
    )
}
