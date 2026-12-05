//! Assets written by the engine from what scripts made: meshes saved as a model, a binary
//! glTF (`.glb`), and textures as PNG images, in a project, imported, placed and built like
//! any others. Each part is a node with its mesh and
//! its material; a material of the project goes in a part's place through the model's import
//! settings (its `.meta`, written beside it), and a part's collider rides in the node's extras
//! (`{"umbara": {"collider": "mesh"}}`), which placing the model turns into a Collider.

use std::collections::BTreeMap;
use std::path::Path;

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::MeshData;

/// What collider a part of a model gets when it's placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColliderKind {
    /// Its triangles as they are: exact, for what doesn't move (a track, a building).
    Mesh,
    /// The convex shape round it: for what moves.
    Convex,
    /// A box round it.
    Box,
}

impl ColliderKind {
    pub fn parse(name: &str) -> Option<ColliderKind> {
        match name.to_ascii_lowercase().as_str() {
            "mesh" => Some(ColliderKind::Mesh),
            "convex" | "convex_hull" => Some(ColliderKind::Convex),
            "box" => Some(ColliderKind::Box),
            _ => None,
        }
    }
}

/// A part's collider, as its node's extras keep it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeCollider {
    pub collider: ColliderKind,
    /// Its physics material's GUID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics_material: Option<String>,
    /// Only reports what enters it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trigger: bool,
}

impl NodeCollider {
    /// A node's collider from its glTF extras, if they name one.
    pub fn from_extras(extras: &str) -> Option<NodeCollider> {
        let v: Value = serde_json::from_str(extras).ok()?;
        serde_json::from_value(v.get("umbara")?.clone()).ok()
    }
}

/// A part's material as the file has it (a project material can replace it by its name).
#[derive(Clone, Debug, PartialEq)]
pub struct PartMaterial {
    pub name: String,
    /// Linear RGBA.
    pub color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    /// Linear light.
    pub emission: [f32; 3],
}

impl Default for PartMaterial {
    fn default() -> Self {
        PartMaterial {
            name: "Default".to_owned(),
            color: [1.0; 4],
            metallic: 0.0,
            roughness: 0.6,
            emission: [0.0; 3],
        }
    }
}

/// A part of a model: a node with a mesh, where it sits in the model, and its material.
#[derive(Clone, Debug)]
pub struct ModelPart {
    pub name: String,
    pub mesh: MeshData,
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub material: PartMaterial,
    pub collider: Option<NodeCollider>,
    /// Placed switched off: a collider's shape alone, not drawn.
    pub hidden: bool,
}

impl ModelPart {
    pub fn new(name: impl Into<String>, mesh: MeshData) -> ModelPart {
        ModelPart {
            name: name.into(),
            mesh,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            material: PartMaterial::default(),
            collider: None,
            hidden: false,
        }
    }
}

/// The binary chunk being written, and its views.
#[derive(Default)]
struct Bin {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Bin {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while !self.data.len().is_multiple_of(4) {
            self.data.push(0);
        }
        let mut v = json!({
            "buffer": 0,
            "byteOffset": self.data.len(),
            "byteLength": bytes.len(),
        });
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.data.extend_from_slice(bytes);
        self.views.push(v);
        self.views.len() - 1
    }

    /// An accessor of float vectors (`N` floats each); `bounds` adds min and max (positions).
    fn floats<const N: usize>(&mut self, items: &[[f32; N]], bounds: bool) -> usize {
        let bytes: Vec<u8> = items
            .as_flattened()
            .iter()
            .flat_map(|f| f.to_le_bytes())
            .collect();
        let view = self.view(&bytes, Some(34962));
        let kind = match N {
            2 => "VEC2",
            3 => "VEC3",
            4 => "VEC4",
            _ => "SCALAR",
        };
        let mut a = json!({
            "bufferView": view,
            "componentType": 5126,
            "count": items.len(),
            "type": kind,
        });
        if bounds && !items.is_empty() {
            let mut lo = [f32::MAX; N];
            let mut hi = [f32::MIN; N];
            for v in items {
                for k in 0..N {
                    lo[k] = lo[k].min(v[k]);
                    hi[k] = hi[k].max(v[k]);
                }
            }
            a["min"] = json!(lo.to_vec());
            a["max"] = json!(hi.to_vec());
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }

    fn indices(&mut self, indices: &[u32]) -> usize {
        let bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(34963));
        self.accessors.push(json!({
            "bufferView": view,
            "componentType": 5125,
            "count": indices.len(),
            "type": "SCALAR",
        }));
        self.accessors.len() - 1
    }
}

/// A model of `parts` as a binary glTF: a node per part under one top node named `name`, its
/// mesh's vertices (positions, normals, tangents, both sets of texture coordinates and the
/// colours it has) and its material. Parts with one material name share it.
pub fn glb(name: &str, parts: &[ModelPart]) -> Vec<u8> {
    let mut bin = Bin::default();
    let mut materials: Vec<Value> = Vec::new();
    let mut material_of: BTreeMap<String, usize> = BTreeMap::new();
    let mut meshes = Vec::new();
    let mut nodes =
        vec![json!({ "name": name, "children": (1..=parts.len()).collect::<Vec<_>>() })];
    for part in parts {
        let m = &part.mesh;
        let mut attributes = serde_json::Map::new();
        attributes.insert("POSITION".into(), json!(bin.floats(&m.positions, true)));
        if m.normals.len() == m.positions.len() {
            attributes.insert("NORMAL".into(), json!(bin.floats(&m.normals, false)));
        }
        if m.tangents.len() == m.positions.len() {
            attributes.insert("TANGENT".into(), json!(bin.floats(&m.tangents, false)));
        }
        if m.uvs.len() == m.positions.len() {
            attributes.insert("TEXCOORD_0".into(), json!(bin.floats(&m.uvs, false)));
        }
        if m.uvs1.len() == m.positions.len() {
            attributes.insert("TEXCOORD_1".into(), json!(bin.floats(&m.uvs1, false)));
        }
        if m.colors.len() == m.positions.len() {
            attributes.insert("COLOR_0".into(), json!(bin.floats(&m.colors, false)));
        }
        let indices = bin.indices(&m.indices);
        let mat = &part.material;
        let material = *material_of.entry(mat.name.clone()).or_insert_with(|| {
            materials.push(json!({
                "name": mat.name,
                "pbrMetallicRoughness": {
                    "baseColorFactor": mat.color.to_vec(),
                    "metallicFactor": mat.metallic,
                    "roughnessFactor": mat.roughness,
                },
                "emissiveFactor": mat.emission.map(|c| c.min(1.0)).to_vec(),
            }));
            materials.len() - 1
        });
        meshes.push(json!({
            "name": part.name,
            "primitives": [{ "attributes": attributes, "indices": indices, "material": material }],
        }));
        let mut node = json!({
            "name": part.name,
            "mesh": meshes.len() - 1,
            "translation": part.position.to_array().to_vec(),
            "rotation": part.rotation.normalize().to_array().to_vec(),
            "scale": part.scale.to_array().to_vec(),
        });
        let mut extras = serde_json::Map::new();
        if let Some(c) = &part.collider
            && let Ok(v) = serde_json::to_value(c)
        {
            extras.insert("umbara".into(), v);
        }
        if part.hidden {
            extras.insert("hidden".into(), json!(true));
        }
        if !extras.is_empty() {
            node["extras"] = Value::Object(extras);
        }
        nodes.push(node);
    }
    while !bin.data.len().is_multiple_of(4) {
        bin.data.push(0);
    }
    let doc = json!({
        "asset": { "version": "2.0", "generator": "Umbara" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "accessors": bin.accessors,
        "bufferViews": bin.views,
        "buffers": [{ "byteLength": bin.data.len() }],
    });
    let mut text = doc.to_string().into_bytes();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let total = 12 + 8 + text.len() + 8 + bin.data.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&(bin.data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin.data);
    out
}

/// The GUID of the asset at `path` (its `.meta`'s); one given and written now if it has no
/// `.meta` yet. None if there's no file there.
pub fn guid_of(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let meta = crate::meta_path(path);
    if let Some(g) = std::fs::read_to_string(&meta)
        .ok()
        .and_then(|t| crate::guid_in(&t))
    {
        return Some(g);
    }
    let guid = crate::new_guid();
    let text = format!("guid = \"{guid}\"\n");
    crate::write_atomic(&meta, text).ok()?;
    Some(guid)
}

/// Saves a model at `path` (a `.glb`, its folders made): the file, and its `.meta` keeping the
/// GUID and import settings it had (a model saved again stays what scenes placed), the
/// materials named in `remap` replaced by those project materials (by GUID). Its GUID.
pub fn save(path: &Path, bytes: &[u8], remap: &BTreeMap<String, String>) -> Result<String, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let meta = crate::meta_path(path);
    let old = std::fs::read_to_string(&meta).ok();
    let read = old
        .as_deref()
        .and_then(|t| toml::from_str::<crate::Meta>(t).ok());
    let guid = read
        .as_ref()
        .map(|m| m.guid.clone())
        .filter(|g| !g.is_empty())
        .or_else(|| old.as_deref().and_then(crate::guid_in))
        .unwrap_or_else(crate::new_guid);
    let mut model = read.and_then(|m| m.model).unwrap_or_default();
    model.remap = remap.clone();
    crate::write_atomic(path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = toml::to_string(&crate::Meta {
        guid: guid.clone(),
        texture: None,
        model: (model != crate::ModelImport::default()).then_some(model),
        audio: None,
    })
    .map_err(|e| e.to_string())?;
    crate::write_atomic(&meta, text).map_err(|e| format!("{}: {e}", meta.display()))?;
    Ok(guid)
}

/// Saves an image at `path` as a PNG (its folders made), with its `.meta`: the GUID it had
/// kept, `import` its settings (what it holds: colours, a normal map, numbers). Its GUID.
pub fn save_texture(
    path: &Path,
    image: &crate::ImageData,
    import: crate::TextureImport,
) -> Result<String, String> {
    let at = |e: String| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| at(e.to_string()))?;
    }
    let img = image.decoded();
    let buffer = image::RgbaImage::from_raw(img.width, img.height, img.rgba)
        .ok_or_else(|| at("its pixels don't fill it".into()))?;
    let mut bytes = Vec::new();
    buffer
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .map_err(|e| at(e.to_string()))?;
    let meta = crate::meta_path(path);
    let guid = std::fs::read_to_string(&meta)
        .ok()
        .and_then(|t| crate::guid_in(&t))
        .unwrap_or_else(crate::new_guid);
    crate::write_atomic(path, bytes).map_err(|e| at(e.to_string()))?;
    let text = toml::to_string(&crate::Meta {
        guid: guid.clone(),
        texture: Some(import),
        model: None,
        audio: None,
    })
    .map_err(|e| e.to_string())?;
    crate::write_atomic(&meta, text).map_err(|e| format!("{}: {e}", meta.display()))?;
    Ok(guid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modeling;

    fn temp(tag: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("umbara-model-file-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::create_dir_all(&d);
        d
    }

    #[test]
    fn a_saved_model_reads_back_as_it_was_made() {
        let dir = temp("roundtrip");
        let road = modeling::cuboid(Vec3::new(8.0, 0.5, 8.0), 0.1, 2);
        let road = modeling::unwrap_lightmap(&modeling::painted(&road, [0.5, 0.25, 1.0, 1.0]));
        let mut a = ModelPart::new("Road", road.clone());
        a.material.name = "Tarmac".into();
        a.material.roughness = 0.9;
        a.collider = Some(NodeCollider {
            collider: ColliderKind::Mesh,
            physics_material: Some("abc".into()),
            trigger: false,
        });
        let mut b = ModelPart::new("Post", modeling::cylinder(0.2, 0.2, 3.0, 8, true));
        b.position = Vec3::new(3.0, 0.0, 0.0);
        b.rotation = Quat::from_rotation_y(0.5);
        b.material.name = "Metal".into();
        b.material.color = [0.5, 0.5, 0.5, 1.0];
        b.material.metallic = 1.0;
        let mut c = ModelPart::new("Shape", modeling::cuboid(Vec3::ONE, 0.0, 0));
        c.material.name = "Tarmac".into();
        c.hidden = true;
        let path = dir.join("Models/Piece.glb");
        let bytes = glb("Piece", &[a, b, c]);
        let mut remap = BTreeMap::new();
        remap.insert("Tarmac".to_owned(), "f00d".to_owned());
        let guid = save(&path, &bytes, &remap).unwrap_or_default();
        assert_eq!(guid.len(), 32);
        let model = crate::import::load_model(&path).unwrap_or_default();
        assert_eq!(model.meshes.len(), 3);
        assert_eq!(model.nodes.len(), 4);
        assert_eq!(model.nodes[0].name, "Piece");
        assert_eq!(model.nodes[0].children, vec![1, 2, 3]);
        let m = &model.meshes[0];
        assert_eq!(m.data.positions, road.positions);
        assert_eq!(m.data.indices, road.indices);
        assert_eq!(m.data.uvs1.len(), road.positions.len());
        assert_eq!(m.data.colors[0], [0.5, 0.25, 1.0, 1.0]);
        assert_eq!(m.material.name, "Tarmac");
        assert!((m.material.roughness - 0.9).abs() < 1e-6);
        assert_eq!(model.meshes[1].material.name, "Metal");
        assert!((model.meshes[1].material.metallic - 1.0).abs() < 1e-6);
        assert!((model.nodes[2].position.x - 3.0).abs() < 1e-6);
        assert_eq!(
            model.nodes[1].collider.as_ref().map(|c| c.collider),
            Some(ColliderKind::Mesh)
        );
        assert_eq!(
            model.nodes[1]
                .collider
                .as_ref()
                .and_then(|c| c.physics_material.clone())
                .as_deref(),
            Some("abc")
        );
        assert!(model.nodes[3].hidden && !model.nodes[2].hidden);
        // Saved again, it keeps its GUID and the import settings changed since.
        let meta = crate::meta_path(&path);
        let text = std::fs::read_to_string(&meta).unwrap_or_default();
        assert!(text.contains("f00d"), "{text}");
        let _ = std::fs::write(&meta, text.replace("scale = 1.0", "scale = 2.0"));
        let again = save(&path, &bytes, &BTreeMap::new()).unwrap_or_default();
        assert_eq!(again, guid);
        let text = std::fs::read_to_string(&meta).unwrap_or_default();
        assert!(
            text.contains("scale = 2.0") && !text.contains("f00d"),
            "{text}"
        );
        // A project's database finds it as a model.
        let (db, _) = crate::AssetDb::open(&dir);
        assert_eq!(db.guid(&path), Some(guid.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn textures_are_saved_as_png_with_their_settings() {
        let dir = temp("texture");
        let img = crate::ImageData {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 128],
            bc: None,
            hdr: Vec::new(),
        };
        let path = dir.join("Textures/Bumps.png");
        let import = crate::TextureImport {
            kind: crate::material::TextureKind::NormalMap,
            ..crate::TextureImport::default()
        };
        let guid = save_texture(&path, &img, import).unwrap_or_default();
        let back = crate::import::load_image(&path).unwrap_or_default();
        assert_eq!(back.rgba, img.rgba);
        assert_eq!(save_texture(&path, &img, import).ok(), Some(guid.clone()));
        let (db, _) = crate::AssetDb::open(&dir);
        let info = db.get(&guid);
        assert!(info.is_some_and(|a| a.texture.kind == crate::material::TextureKind::NormalMap));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn guids_of_files_are_read_or_given() {
        let dir = temp("guids");
        let p = dir.join("Tarmac.umat");
        assert_eq!(guid_of(&p), None);
        let _ = std::fs::write(&p, "()");
        let g = guid_of(&p).unwrap_or_default();
        assert_eq!(g.len(), 32);
        assert_eq!(guid_of(&p), Some(g.clone()));
        let (db, _) = crate::AssetDb::open(&dir);
        assert_eq!(db.guid(&p), Some(g.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
