//! Meshes and textures made by scripts (`Mesh.create`, `Mesh.box`, `Mesh.sweep`…,
//! `Texture.create`): put in [`umbara_assets::generated`], where renderers find them by the
//! name the script gets. A texture's pixels are kept here, edited, and published by `apply`.
//! What a runtime made goes when it does, unless it's saved into the project (`Model.save`,
//! `texture:save`) where there's one: in the editor and from the command line.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use glam::{Mat4, Quat, Vec2, Vec3};
use mlua::{Lua, Table, Value};
use umbara_assets::generated;
use umbara_assets::material::{TextureFilter, TextureImport, TextureKind, TextureWrap};
use umbara_assets::model_file::{self, ColliderKind, ModelPart, NodeCollider, PartMaterial};
use umbara_assets::modeling::{self, LoftOptions, Projection, SweepOptions};
use umbara_assets::{ImageData, MeshData};

/// What a runtime's scripts made: their names, and the textures' pixels being edited.
#[derive(Default)]
pub(crate) struct Made {
    meshes: Vec<String>,
    textures: HashMap<String, ImageData>,
    /// The project's Assets folder, where `Model.save` and `texture:save` write; none in a
    /// built game.
    pub(crate) assets: Option<PathBuf>,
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
    let uvs2 = vectors(t, "uvs2")?.map(|v| v.into_iter().map(|v| [v.x, v.y]).collect());
    let mut mesh = MeshData::new(positions, normals, uvs, indices).with_uv1(uvs2);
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
            if !mesh.uvs1.is_empty() {
                t.set(
                    "uvs2",
                    list(
                        mesh.uvs1
                            .iter()
                            .map(|u| Vec3::new(u[0], u[1], 0.0))
                            .collect(),
                    )?,
                )?;
            }
            if !mesh.colors.is_empty() {
                let to_srgb = |c: f32| {
                    if c <= 0.003_130_8 {
                        c * 12.92
                    } else {
                        1.055 * c.max(0.0).powf(1.0 / 2.4) - 0.055
                    }
                };
                t.set(
                    "colors",
                    list(
                        mesh.colors
                            .iter()
                            .map(|c| Vec3::new(to_srgb(c[0]), to_srgb(c[1]), to_srgb(c[2])))
                            .collect(),
                    )?,
                )?;
                let alphas = lua.create_table_with_capacity(mesh.colors.len(), 0)?;
                for (i, c) in mesh.colors.iter().enumerate() {
                    alphas.raw_set(i + 1, c[3])?;
                }
                t.set("alphas", alphas)?;
            }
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
    register_modelling(lua, engine, made.clone())?;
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

// ---- Modelling: primitives, shapes made into surfaces, changes, saving ----

fn opt<T: mlua::FromLua>(o: Option<&Table>, key: &str) -> mlua::Result<Option<T>> {
    match o {
        Some(t) => t.get::<Option<T>>(key),
        None => Ok(None),
    }
}

fn number(o: Option<&Table>, key: &str, default: f32) -> mlua::Result<f32> {
    Ok(opt::<f32>(o, key)?.unwrap_or(default))
}

fn count(o: Option<&Table>, key: &str, default: u32) -> mlua::Result<u32> {
    Ok(opt::<f64>(o, key)?.map_or(default, |n| n.max(0.0).round() as u32))
}

fn flag(o: Option<&Table>, key: &str, default: bool) -> mlua::Result<bool> {
    Ok(opt::<bool>(o, key)?.unwrap_or(default))
}

fn vector(o: Option<&Table>, key: &str) -> mlua::Result<Option<Vec3>> {
    match o.map(|t| t.get::<Value>(key)).transpose()? {
        Some(Value::Vector(v)) => Ok(Some(vec3(v))),
        Some(Value::Nil) | None => Ok(None),
        Some(other) => Err(mlua::Error::runtime(format!(
            "{key} is a vector, not {}",
            other.type_name()
        ))),
    }
}

/// A size: a number (the same each way) or a vector.
fn size(v: Value, default: Vec3) -> mlua::Result<Vec3> {
    match v {
        Value::Nil => Ok(default),
        Value::Integer(n) => Ok(Vec3::splat(n as f32)),
        Value::Number(n) => Ok(Vec3::splat(n as f32)),
        Value::Vector(v) => Ok(vec3(v)),
        other => Err(mlua::Error::runtime(format!(
            "a size is a number or a vector, not {}",
            other.type_name()
        ))),
    }
}

/// A rotation: a Quat, or Euler angles in degrees (as `transform.rotation` holds them).
fn rotation(v: Value) -> mlua::Result<Quat> {
    match v {
        Value::Nil => Ok(Quat::IDENTITY),
        Value::Vector(v) => Ok(crate::from_euler_degrees(vec3(v))),
        Value::UserData(u) => Ok(u.borrow::<crate::quat::LuaQuat>()?.0),
        other => Err(mlua::Error::runtime(format!(
            "a rotation is a Quat or a vector of degrees, not {}",
            other.type_name()
        ))),
    }
}

/// `position`, `rotation` and `scale` of a table, as a matrix.
fn placement(t: Option<&Table>) -> mlua::Result<Mat4> {
    let Some(t) = t else {
        return Ok(Mat4::IDENTITY);
    };
    let position = vector(Some(t), "position")?.unwrap_or(Vec3::ZERO);
    Ok(Mat4::from_scale_rotation_translation(
        size(t.get("scale")?, Vec3::ONE)?,
        rotation(t.get("rotation")?)?,
        position,
    ))
}

fn points3(v: Value, what: &str) -> mlua::Result<Vec<Vec3>> {
    match v {
        Value::Table(list) => list
            .sequence_values::<Value>()
            .map(|p| match p? {
                Value::Vector(v) => Ok(vec3(v)),
                other => Err(mlua::Error::runtime(format!(
                    "{what} holds vectors, not {}",
                    other.type_name()
                ))),
            })
            .collect(),
        other => Err(mlua::Error::runtime(format!(
            "{what} is a list of vectors, not {}",
            other.type_name()
        ))),
    }
}

fn points2(v: Value, what: &str) -> mlua::Result<Vec<Vec2>> {
    Ok(points3(v, what)?
        .into_iter()
        .map(|p| p.truncate())
        .collect())
}

fn numbers(v: Value, what: &str) -> mlua::Result<Option<Vec<f32>>> {
    match v {
        Value::Nil => Ok(None),
        Value::Table(list) => list
            .sequence_values::<f32>()
            .collect::<mlua::Result<_>>()
            .map(Some),
        other => Err(mlua::Error::runtime(format!(
            "{what} is a list of numbers, not {}",
            other.type_name()
        ))),
    }
}

fn linear(c: Vec3) -> [f32; 3] {
    [
        srgb_to_linear(c.x),
        srgb_to_linear(c.y),
        srgb_to_linear(c.z),
    ]
}

fn mesh_named(name: &str) -> mlua::Result<std::sync::Arc<MeshData>> {
    generated::mesh(name).ok_or_else(|| mlua::Error::runtime("the mesh was destroyed"))
}

/// A path under the project's Assets folder: given as `Models/Track.glb` (or
/// `Assets/Models/…`), never out of it. `ext`: the extension it must have (added if missing).
pub(crate) fn asset_file(
    assets: Option<&Path>,
    path: &str,
    ext: Option<&str>,
    what: &str,
) -> mlua::Result<PathBuf> {
    let Some(assets) = assets else {
        return Err(mlua::Error::runtime(format!(
            "{what}: saving assets works in the editor and umbara-cli, not in a built game"
        )));
    };
    let clean = path.replace('\\', "/");
    let clean = clean.strip_prefix("Assets/").unwrap_or(&clean);
    let parts: Vec<&str> = clean
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.is_empty() || clean.starts_with('/') || clean.contains(':') || parts.contains(&"..") {
        return Err(mlua::Error::runtime(format!(
            "{what}: {path:?} isn't a path under Assets/ (\"Models/Track.glb\")"
        )));
    }
    let mut out = assets.to_path_buf();
    for p in &parts {
        out.push(p);
    }
    if let Some(ext) = ext
        && !out.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
    {
        let mut name = out
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        name.push(".");
        name.push(ext);
        out.set_file_name(name);
    }
    Ok(out)
}

fn projection(o: Option<&Table>) -> mlua::Result<Projection> {
    let mode = opt::<String>(o, "mode")?.unwrap_or_else(|| "box".into());
    let axis = opt::<String>(o, "axis")?.unwrap_or_else(|| "y".into());
    Ok(match mode.as_str() {
        "box" => Projection::Box,
        "planar" => Projection::Planar(match axis.as_str() {
            "x" => 0,
            "z" => 2,
            "y" => 1,
            other => {
                return Err(mlua::Error::runtime(format!(
                    "project_uvs: axis is \"x\", \"y\" or \"z\", not {other:?}"
                )));
            }
        }),
        "cylindrical" => Projection::Cylindrical,
        "spherical" => Projection::Spherical,
        other => {
            return Err(mlua::Error::runtime(format!(
                "project_uvs: {other:?} isn't a projection (\"box\", \"planar\", \"cylindrical\", \"spherical\")"
            )));
        }
    })
}

/// Which set of texture coordinates (`set` 1 or 2 in scripts) as an index.
fn uv_set(o: Option<&Table>) -> mlua::Result<usize> {
    match count(o, "set", 1)? {
        1 => Ok(0),
        2 => Ok(1),
        n => Err(mlua::Error::runtime(format!(
            "set is 1 (the first texture coordinates) or 2 (the lightmap's), not {n}"
        ))),
    }
}

fn uv_scale(o: Option<&Table>) -> mlua::Result<Vec2> {
    Ok(size(opt::<Value>(o, "scale")?.unwrap_or(Value::Nil), Vec3::ONE)?.truncate())
}

/// A mesh made by `kind` from `a` and `b` (a shape, a path, rings) and options `o`.
fn make(kind: &str, a: Value, b: Value, o: Option<&Table>) -> mlua::Result<MeshData> {
    let smooth = number(o, "smooth", 60.0)?;
    Ok(match kind {
        "box" => modeling::cuboid(
            size(opt(o, "size")?.unwrap_or(Value::Nil), Vec3::ONE)?,
            number(o, "bevel", 0.0)?,
            count(o, "segments", 2)?,
        ),
        "plane" => {
            let s = size(opt(o, "size")?.unwrap_or(Value::Nil), Vec3::splat(10.0))?;
            let cells = count(o, "cells", 1)?;
            modeling::plane(Vec2::new(s.x, s.z), [cells, cells])
        }
        "sphere" => modeling::sphere(
            number(o, "radius", 0.5)?,
            count(o, "segments", 24)?,
            count(o, "rings", 12)?,
        ),
        "cylinder" => {
            let r = number(o, "radius", 0.5)?;
            modeling::cylinder(
                r,
                number(o, "top_radius", r)?,
                number(o, "height", 1.0)?,
                count(o, "segments", 24)?,
                flag(o, "caps", true)?,
            )
        }
        "torus" => modeling::torus(
            number(o, "radius", 1.0)?,
            number(o, "tube", 0.25)?,
            count(o, "segments", 24)?,
            count(o, "sides", 12)?,
        ),
        "extrude" => modeling::extrude(
            &points2(a, "Mesh.extrude's shape")?,
            number(o, "depth", 1.0)?,
            number(o, "bevel", 0.0)?,
            count(o, "segments", 2)?,
            flag(o, "caps", true)?,
        ),
        "lathe" => modeling::lathe(
            &points2(a, "Mesh.lathe's profile")?,
            count(o, "segments", 24)?,
            number(o, "angle", 360.0)?,
            smooth,
        ),
        "loft" => {
            let Value::Table(list) = a else {
                return Err(mlua::Error::runtime("Mesh.loft takes a list of rings"));
            };
            let rings = list
                .sequence_values::<Value>()
                .map(|r| points3(r?, "a ring"))
                .collect::<mlua::Result<Vec<_>>>()?;
            if rings.windows(2).any(|w| w[0].len() != w[1].len()) {
                return Err(mlua::Error::runtime(
                    "Mesh.loft: every ring needs as many points",
                ));
            }
            modeling::loft(
                &rings,
                LoftOptions {
                    closed: flag(o, "closed", false)?,
                    looped: flag(o, "loop", false)?,
                    caps: flag(o, "caps", false)?,
                    flip: flag(o, "flip", false)?,
                    smooth_angle: smooth,
                },
            )
        }
        "sweep" => {
            let profile = points2(a, "Mesh.sweep's profile")?;
            let path = points3(b, "Mesh.sweep's path")?;
            let ups = match opt::<Value>(o, "ups")? {
                Some(v @ Value::Table(_)) => Some(points3(v, "ups")?),
                _ => None,
            };
            let o2 = SweepOptions {
                ups,
                up: vector(o, "up")?,
                rolls: numbers(opt(o, "rolls")?.unwrap_or(Value::Nil), "rolls")?,
                scales: numbers(opt(o, "scales")?.unwrap_or(Value::Nil), "scales")?,
                closed: flag(o, "closed", false)?,
                looped: flag(o, "loop", false)?,
                caps: flag(o, "caps", false)?,
                flip: flag(o, "flip", false)?,
                smooth_angle: smooth,
            };
            modeling::sweep(&profile, &path, &o2)
        }
        other => return Err(mlua::Error::runtime(format!("no mesh kind {other:?}"))),
    })
}

/// `op` done to a mesh, with options `o`.
fn edit(mesh: &MeshData, op: &str, o: Option<&Table>) -> mlua::Result<MeshData> {
    Ok(match op {
        "transform" => modeling::transformed(mesh, placement(o)?),
        "normals" => modeling::normals_by_angle(mesh, number(o, "angle", 60.0)?),
        "flip" => modeling::flipped(mesh),
        "project_uvs" => {
            let projector = placement(o)?;
            let offset = vector(o, "offset")?.unwrap_or(Vec3::ZERO).truncate();
            modeling::project_uvs(
                mesh,
                projection(o)?,
                projector.inverse(),
                uv_scale(o)?,
                offset,
                uv_set(o)?,
            )
        }
        "transform_uvs" => modeling::transform_uvs(
            mesh,
            uv_set(o)?,
            uv_scale(o)?,
            number(o, "rotation", 0.0)?,
            vector(o, "offset")?.unwrap_or(Vec3::ZERO).truncate(),
        ),
        "unwrap" => modeling::unwrap_lightmap(mesh),
        "paint" => {
            let c = vector(o, "color")?.unwrap_or(Vec3::ONE);
            let [r, g, b] = linear(c);
            modeling::painted(mesh, [r, g, b, number(o, "alpha", 1.0)?])
        }
        other => return Err(mlua::Error::runtime(format!("no mesh change {other:?}"))),
    })
}

/// A part of a model from a script's table: its mesh (by name), name, placement, material,
/// collider. `remap` gets the project materials parts name.
fn part(
    t: &Table,
    i: usize,
    assets: Option<&Path>,
    remap: &mut BTreeMap<String, String>,
) -> mlua::Result<ModelPart> {
    let guid: String = t
        .get::<Option<String>>("guid")?
        .ok_or_else(|| mlua::Error::runtime(format!("Model.save: part {i} has no mesh")))?;
    let mesh = mesh_named(&guid)?;
    let name = t
        .get::<Option<String>>("name")?
        .unwrap_or_else(|| format!("Part {i}"));
    // A file can't hold a mesh of nothing (its corners' bounds would be missing): say which
    // part, as an empty mesh is easy to make by mistake (Mesh.merge of a list whose first
    // item is nil merges nothing).
    if mesh.indices.is_empty() || mesh.positions.is_empty() {
        return Err(mlua::Error::runtime(format!(
            "Model.save: part {i} ({name}) has no triangles"
        )));
    }
    let mut p = ModelPart::new(name, (*mesh).clone());
    p.position = vector(Some(t), "position")?.unwrap_or(Vec3::ZERO);
    p.rotation = rotation(t.get("rotation")?)?;
    p.scale = size(t.get("scale")?, Vec3::ONE)?;
    p.material = match t.get::<Value>("material")? {
        Value::Nil => PartMaterial::default(),
        Value::String(s) => {
            let rel = s.to_str()?.to_string();
            let file = asset_file(assets, &rel, None, "Model.save")?;
            let guid = model_file::guid_of(&file).ok_or_else(|| {
                mlua::Error::runtime(format!("Model.save: there's no material at {rel}"))
            })?;
            let name = file
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| rel.clone());
            remap.insert(name.clone(), guid);
            PartMaterial {
                name,
                ..PartMaterial::default()
            }
        }
        Value::Table(m) => {
            let m = Some(&m);
            let color = vector(m, "color")?.unwrap_or(Vec3::ONE);
            let [r, g, b] = linear(color);
            PartMaterial {
                name: opt::<String>(m, "name")?.unwrap_or_else(|| format!("Material {i}")),
                color: [r, g, b, number(m, "alpha", 1.0)?],
                metallic: number(m, "metallic", 0.0)?,
                roughness: number(m, "roughness", 0.6)?,
                emission: linear(vector(m, "emission")?.unwrap_or(Vec3::ZERO)),
            }
        }
        other => {
            return Err(mlua::Error::runtime(format!(
                "Model.save: a part's material is a path or a table, not {}",
                other.type_name()
            )));
        }
    };
    if let Some(kind) = t.get::<Option<String>>("collider")? {
        let collider = ColliderKind::parse(&kind).ok_or_else(|| {
            mlua::Error::runtime(format!(
                "Model.save: collider is \"mesh\", \"convex\" or \"box\", not {kind:?}"
            ))
        })?;
        let physics_material = match t.get::<Option<String>>("physics_material")? {
            Some(rel) => {
                let file = asset_file(assets, &rel, None, "Model.save")?;
                Some(model_file::guid_of(&file).ok_or_else(|| {
                    mlua::Error::runtime(format!(
                        "Model.save: there's no physics material at {rel}"
                    ))
                })?)
            }
            None => None,
        };
        p.collider = Some(NodeCollider {
            collider,
            physics_material,
            trigger: t.get::<Option<bool>>("trigger")?.unwrap_or(false),
        });
    }
    p.hidden = t.get::<Option<bool>>("hidden")?.unwrap_or(false);
    Ok(p)
}

/// The engine functions behind modelling: `Mesh.box`… (mesh_make), a mesh's changes
/// (mesh_edit), `copy`, `Mesh.merge`, `bounds`, `Model.save` and `texture:save`.
fn register_modelling(lua: &Lua, engine: &Table, made: Shared) -> mlua::Result<()> {
    let keep = |m: &Shared, mesh: MeshData| -> String {
        let n = generated::new_name("mesh");
        m.borrow_mut().meshes.push(n.clone());
        generated::set_mesh(&n, mesh);
        n
    };
    let m = made.clone();
    engine.set(
        "mesh_make",
        lua.create_function(
            move |_, (kind, a, b, o): (String, Value, Value, Option<Table>)| {
                let mesh = make(&kind, a, b, o.as_ref())?;
                Ok(keep(&m, mesh))
            },
        )?,
    )?;
    engine.set(
        "mesh_edit",
        lua.create_function(|_, (name, op, o): (String, String, Option<Table>)| {
            let mesh = mesh_named(&name)?;
            let changed = edit(&mesh, &op, o.as_ref())?;
            generated::set_mesh(&name, changed);
            Ok(())
        })?,
    )?;
    let m = made.clone();
    engine.set(
        "mesh_copy",
        lua.create_function(move |_, name: String| {
            let mesh = mesh_named(&name)?;
            Ok(keep(&m, (*mesh).clone()))
        })?,
    )?;
    let m = made.clone();
    engine.set(
        "mesh_merge",
        lua.create_function(move |_, parts: Table| {
            let mut meshes = Vec::new();
            for p in parts.sequence_values::<Table>() {
                let p = p?;
                let guid: String = p.get("guid")?;
                meshes.push((mesh_named(&guid)?, placement(Some(&p))?));
            }
            let refs: Vec<(&MeshData, Mat4)> = meshes.iter().map(|(m, x)| (&**m, *x)).collect();
            Ok(keep(&m, modeling::rebuilt(MeshData::merged(&refs))))
        })?,
    )?;
    engine.set(
        "mesh_info",
        lua.create_function(|_, name: String| {
            let mesh = mesh_named(&name)?;
            Ok((
                mlua::Vector::new(mesh.min.x, mesh.min.y, mesh.min.z),
                mlua::Vector::new(mesh.max.x, mesh.max.y, mesh.max.z),
                mesh.positions.len(),
                mesh.indices.len() / 3,
            ))
        })?,
    )?;
    let m = made.clone();
    engine.set(
        "model_save",
        lua.create_function(move |_, (path, parts): (String, Table)| {
            let assets = m.borrow().assets.clone();
            let file = asset_file(assets.as_deref(), &path, Some("glb"), "Model.save")?;
            let mut remap = BTreeMap::new();
            let mut list = Vec::new();
            for (i, p) in parts.sequence_values::<Table>().enumerate() {
                list.push(part(&p?, i + 1, assets.as_deref(), &mut remap)?);
            }
            if list.is_empty() {
                return Err(mlua::Error::runtime("Model.save: no parts to save"));
            }
            let name = file
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            model_file::save(&file, &model_file::glb(&name, &list), &remap)
                .map_err(mlua::Error::runtime)
        })?,
    )?;
    let m = made;
    engine.set(
        "texture_save",
        lua.create_function(
            move |_, (name, path, kind, filter, wrap): (String, String, Option<String>, Option<String>, Option<String>)| {
                let made = m.borrow();
                let img = made
                    .textures
                    .get(&name)
                    .ok_or_else(|| mlua::Error::runtime("the texture was destroyed"))?;
                let file = asset_file(made.assets.as_deref(), &path, Some("png"), "texture:save")?;
                let import = TextureImport {
                    kind: match kind.as_deref() {
                        None | Some("color") => TextureKind::Color,
                        Some("normal") => TextureKind::NormalMap,
                        Some("data") => TextureKind::Data,
                        Some(other) => {
                            return Err(mlua::Error::runtime(format!(
                                "texture:save: kind is \"color\", \"normal\" or \"data\", not {other:?}"
                            )));
                        }
                    },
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
                model_file::save_texture(&file, img, import).map_err(mlua::Error::runtime)
            },
        )?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_paths_stay_under_assets() {
        let root = Path::new("/p/Assets");
        let ok = |p: &str, ext| asset_file(Some(root), p, ext, "t").ok();
        assert_eq!(
            ok("Models/A.glb", Some("glb")),
            Some(root.join("Models").join("A.glb"))
        );
        assert_eq!(
            ok("Assets/Models/A", Some("glb")),
            Some(root.join("Models").join("A.glb"))
        );
        assert_eq!(
            ok("Textures\\T.PNG", Some("png")),
            Some(root.join("Textures").join("T.PNG"))
        );
        for bad in [
            "../Escape.glb",
            "/abs.glb",
            "C:/x.glb",
            "",
            "Models/../../x.glb",
        ] {
            assert!(ok(bad, Some("glb")).is_none(), "{bad}");
        }
        let built = asset_file(None, "Models/A.glb", None, "Model.save");
        assert!(built.is_err_and(|e| e.to_string().contains("not in a built game")));
    }
}
