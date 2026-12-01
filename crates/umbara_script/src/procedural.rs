//! Meshes and textures made by scripts (`Mesh.create`, `Texture.create`): put in
//! [`umbara_assets::generated`], where renderers find them by the name the script gets. A
//! texture's pixels are kept here, edited, and published by `apply`. What a runtime made goes
//! when it does.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use glam::Vec3;
use mlua::{Lua, Table, Value};
use umbara_assets::generated;
use umbara_assets::material::{TextureFilter, TextureImport, TextureKind, TextureWrap};
use umbara_assets::{ImageData, MeshData};

/// What a runtime's scripts made: their names, and the textures' pixels being edited.
#[derive(Default)]
pub(crate) struct Made {
    meshes: Vec<String>,
    textures: HashMap<String, ImageData>,
}

impl Drop for Made {
    fn drop(&mut self) {
        for name in self.meshes.iter().chain(self.textures.keys()) {
            generated::remove(name);
        }
    }
}

pub(crate) type Shared = Rc<RefCell<Made>>;

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn vectors(t: &Table, key: &str) -> mlua::Result<Option<Vec<Vec3>>> {
    match t.get::<Value>(key)? {
        Value::Table(list) => {
            let mut out = Vec::with_capacity(list.raw_len());
            for v in list.sequence_values::<Value>() {
                match v? {
                    Value::Vector(v) => out.push(Vec3::new(v.x(), v.y(), v.z())),
                    // A field's declaration (`Color(1, 0, 0)`): its value.
                    Value::Table(f)
                        if matches!(f.raw_get::<Value>("default"), Ok(Value::Vector(_))) =>
                    {
                        if let Ok(Value::Vector(v)) = f.raw_get::<Value>("default") {
                            out.push(Vec3::new(v.x(), v.y(), v.z()));
                        }
                    }
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "Mesh: {key} holds vectors, not {}",
                            other.type_name()
                        )));
                    }
                }
            }
            Ok(Some(out))
        }
        Value::Nil => Ok(None),
        other => Err(mlua::Error::runtime(format!(
            "Mesh: {key} is a list of vectors, not {}",
            other.type_name()
        ))),
    }
}

/// A mesh from a script's table: `vertices`, `triangles` (1-based, three per triangle),
/// and if it has them `normals`, `uvs` (vectors' x and y), `colors` (sRGB), `alphas`.
fn mesh_from(t: &Table) -> mlua::Result<MeshData> {
    let positions: Vec<[f32; 3]> = vectors(t, "vertices")?
        .unwrap_or_default()
        .into_iter()
        .map(|v| v.to_array())
        .collect();
    let n = positions.len();
    let mut indices = Vec::new();
    if let Value::Table(tris) = t.get::<Value>("triangles")? {
        for i in tris.sequence_values::<f64>() {
            let i = i?;
            if !(i >= 1.0 && (i as usize) <= n) {
                return Err(mlua::Error::runtime(format!(
                    "Mesh: triangle corner {i} isn't one of the {n} vertices (they're 1 to {n})"
                )));
            }
            indices.push(i as u32 - 1);
        }
    }
    if indices.len() % 3 != 0 {
        return Err(mlua::Error::runtime(
            "Mesh: triangles takes three corners for each triangle",
        ));
    }
    let normals = vectors(t, "normals")?.map(|v| v.into_iter().map(|v| v.to_array()).collect());
    let uvs = vectors(t, "uvs")?.map(|v| v.into_iter().map(|v| [v.x, v.y]).collect());
    let mut mesh = MeshData::new(positions, normals, uvs, indices);
    if let Some(colors) = vectors(t, "colors")?
        && colors.len() == n
    {
        let alphas: Vec<f32> = match t.get::<Value>("alphas")? {
            Value::Table(a) => a.sequence_values::<f32>().collect::<mlua::Result<_>>()?,
            _ => Vec::new(),
        };
        mesh.colors = colors
            .iter()
            .enumerate()
            .map(|(i, c)| {
                [
                    srgb_to_linear(c.x),
                    srgb_to_linear(c.y),
                    srgb_to_linear(c.z),
                    alphas.get(i).copied().unwrap_or(1.0),
                ]
            })
            .collect();
    }
    Ok(mesh)
}

fn pixel(c: Vec3, alpha: Option<f32>) -> [u8; 4] {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [b(c.x), b(c.y), b(c.z), b(alpha.unwrap_or(1.0))]
}

fn vec3(v: mlua::Vector) -> Vec3 {
    Vec3::new(v.x(), v.y(), v.z())
}

/// The engine functions behind `Mesh.create` and `Texture.create`.
pub(crate) fn register(lua: &Lua, engine: &Table, made: Shared) -> mlua::Result<()> {
    let m = made.clone();
    engine.set(
        "mesh_set",
        lua.create_function(move |_, (name, t): (Option<String>, Table)| {
            let mesh = mesh_from(&t)?;
            let name = name.unwrap_or_else(|| {
                let n = generated::new_name("mesh");
                m.borrow_mut().meshes.push(n.clone());
                n
            });
            generated::set_mesh(&name, mesh);
            Ok(name)
        })?,
    )?;
    engine.set(
        "mesh_get",
        lua.create_function(|lua, name: String| {
            let Some(mesh) = generated::mesh(&name) else {
                return Ok(Value::Nil);
            };
            let t = lua.create_table()?;
            let list = |v: Vec<Vec3>| -> mlua::Result<Table> {
                let l = lua.create_table_with_capacity(v.len(), 0)?;
                for (i, v) in v.into_iter().enumerate() {
                    l.raw_set(i + 1, mlua::Vector::new(v.x, v.y, v.z))?;
                }
                Ok(l)
            };
            t.set(
                "vertices",
                list(mesh.positions.iter().map(|p| Vec3::from(*p)).collect())?,
            )?;
            t.set(
                "normals",
                list(mesh.normals.iter().map(|p| Vec3::from(*p)).collect())?,
            )?;
            t.set(
                "uvs",
                list(
                    mesh.uvs
                        .iter()
                        .map(|u| Vec3::new(u[0], u[1], 0.0))
                        .collect(),
                )?,
            )?;
            let tris = lua.create_table_with_capacity(mesh.indices.len(), 0)?;
            for (i, v) in mesh.indices.iter().enumerate() {
                tris.raw_set(i + 1, f64::from(*v) + 1.0)?;
            }
            t.set("triangles", tris)?;
            Ok(Value::Table(t))
        })?,
    )?;
    let m = made.clone();
    engine.set(
        "generated_remove",
        lua.create_function(move |_, name: String| {
            let mut made = m.borrow_mut();
            made.meshes.retain(|n| *n != name);
            made.textures.remove(&name);
            generated::remove(&name);
            Ok(())
        })?,
    )?;
    let m = made.clone();
    engine.set(
        "texture_new",
        lua.create_function(move |_, (w, h): (u32, u32)| {
            if w == 0 || h == 0 || w > 8192 || h > 8192 {
                return Err(mlua::Error::runtime(format!(
                    "Texture.create: {w} × {h} pixels (1 to 8192 a side)"
                )));
            }
            let name = generated::new_name("texture");
            let image = ImageData {
                width: w,
                height: h,
                rgba: vec![0; (w * h * 4) as usize],
                bc: None,
                hdr: Vec::new(),
            };
            m.borrow_mut().textures.insert(name.clone(), image);
            Ok(name)
        })?,
    )?;
    let m = made.clone();
    engine.set(
        "texture_pixel",
        lua.create_function(
            move |_, (name, x, y, c, a): (String, i64, i64, Option<mlua::Vector>, Option<f32>)| {
                let mut made = m.borrow_mut();
                let img = made
                    .textures
                    .get_mut(&name)
                    .ok_or_else(|| mlua::Error::runtime("the texture was destroyed"))?;
                if x < 0 || y < 0 || x >= i64::from(img.width) || y >= i64::from(img.height) {
                    return Ok((None, None));
                }
                let at = ((y as u32 * img.width + x as u32) * 4) as usize;
                if let Some(c) = c {
                    img.rgba[at..at + 4].copy_from_slice(&pixel(vec3(c), a));
                    return Ok((None, None));
                }
                let p = &img.rgba[at..at + 4];
                let f = |b: u8| f32::from(b) / 255.0;
                Ok((
                    Some(mlua::Vector::new(f(p[0]), f(p[1]), f(p[2]))),
                    Some(f(p[3])),
                ))
            },
        )?,
    )?;
    let m = made.clone();
    engine.set(
        "texture_fill",
        lua.create_function(
            move |_, (name, c, a): (String, mlua::Vector, Option<f32>)| {
                let mut made = m.borrow_mut();
                let img = made
                    .textures
                    .get_mut(&name)
                    .ok_or_else(|| mlua::Error::runtime("the texture was destroyed"))?;
                let p = pixel(vec3(c), a);
                for px in img.rgba.chunks_mut(4) {
                    px.copy_from_slice(&p);
                }
                Ok(())
            },
        )?,
    )?;
    let m = made.clone();
    engine.set(
        "texture_set_pixels",
        lua.create_function(
            move |_, (name, colors, alphas): (String, Table, Option<Table>)| {
                let mut made = m.borrow_mut();
                let img = made
                    .textures
                    .get_mut(&name)
                    .ok_or_else(|| mlua::Error::runtime("the texture was destroyed"))?;
                let count = (img.width * img.height) as usize;
                for (i, c) in colors.sequence_values::<mlua::Vector>().enumerate() {
                    if i >= count {
                        break;
                    }
                    let a = match &alphas {
                        Some(t) => t.raw_get::<Option<f32>>(i + 1)?,
                        None => None,
                    };
                    img.rgba[i * 4..i * 4 + 4].copy_from_slice(&pixel(vec3(c?), a));
                }
                Ok(())
            },
        )?,
    )?;
    let m = made;
    engine.set(
        "texture_apply",
        lua.create_function(
            move |_, (name, filter, wrap): (String, Option<String>, Option<String>)| {
                let made = m.borrow();
                let img = made
                    .textures
                    .get(&name)
                    .ok_or_else(|| mlua::Error::runtime("the texture was destroyed"))?;
                let import = TextureImport {
                    kind: TextureKind::Color,
                    filter: match filter.as_deref() {
                        Some("point") => TextureFilter::Point,
                        _ => TextureFilter::default(),
                    },
                    wrap: match wrap.as_deref() {
                        Some("clamp") => TextureWrap::Clamp,
                        _ => TextureWrap::default(),
                    },
                    ..TextureImport::default()
                };
                generated::set_image(&name, img.clone(), import);
                Ok(())
            },
        )?,
    )?;
    Ok(())
}
