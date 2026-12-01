//! `.blend` files through Blender: when it's installed, it opens the file in the background
//! and exports it as glTF (modifiers applied, with its lights and cameras), which is imported as
//! any glTF model. The import cache keeps the result, so Blender runs again only when the file
//! changes.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// The program the user chose (Preferences); `None`: look for it.
static CHOSEN: RwLock<Option<PathBuf>> = RwLock::new(None);

/// What Blender runs: export the open file as GLB to the path after `--`.
const EXPORT: &str = "import bpy, sys
out = sys.argv[sys.argv.index('--') + 1]
bpy.ops.export_scene.gltf(filepath=out, export_format='GLB', export_apply=True, \
export_cameras=True, export_lights=True, export_yup=True)";

/// Uses `path` as Blender (an empty or missing one: look for it).
pub fn set_path(path: Option<PathBuf>) {
    let path = path.filter(|p| !p.as_os_str().is_empty());
    if let Ok(mut chosen) = CHOSEN.write()
        && *chosen != path
    {
        *chosen = path;
    }
}

/// Where Blender is: the one chosen, or one found on the `PATH` or where its installers put
/// it (the newest version).
pub fn find() -> Option<PathBuf> {
    if let Some(p) = CHOSEN.read().ok().and_then(|c| c.clone()) {
        return p.is_file().then_some(p);
    }
    let exe = if cfg!(windows) {
        "blender.exe"
    } else {
        "blender"
    };
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let p = dir.join(exe);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    installed().into_iter().find(|p| p.is_file())
}

/// Where Blender's installers put it, newest versions first.
fn installed() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            let Some(root) = std::env::var_os(var) else {
                continue;
            };
            let foundation = PathBuf::from(root).join("Blender Foundation");
            let mut versions: Vec<PathBuf> = std::fs::read_dir(&foundation)
                .map(|rd| rd.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            versions.sort_by_key(|p| std::cmp::Reverse(version_of(p)));
            out.extend(versions.into_iter().map(|v| v.join("blender.exe")));
        }
        if let Some(root) = std::env::var_os("ProgramFiles(x86)") {
            out.push(PathBuf::from(root).join("Steam/steamapps/common/Blender/blender.exe"));
        }
    } else if cfg!(target_os = "macos") {
        out.push("/Applications/Blender.app/Contents/MacOS/Blender".into());
        if let Some(home) = std::env::var_os("HOME") {
            out.push(PathBuf::from(home).join("Applications/Blender.app/Contents/MacOS/Blender"));
        }
    } else {
        for p in [
            "/usr/bin/blender",
            "/usr/local/bin/blender",
            "/snap/bin/blender",
        ] {
            out.push(p.into());
        }
    }
    out
}

/// The version numbers in a folder's name ("Blender 4.2" → [4, 2]), to sort by.
fn version_of(p: &Path) -> Vec<u32> {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse().ok())
        .collect()
}

/// Exports `blend` as a GLB file at `out` with Blender.
pub fn to_glb(blend: &Path, out: &Path) -> Result<(), String> {
    let blender = find().ok_or(
        "importing .blend files needs Blender: install it, or tell the editor where it is \
         (Preferences > External Tools)",
    )?;
    let mut cmd = std::process::Command::new(&blender);
    cmd.arg("--background")
        .arg("--factory-startup")
        .arg(blend)
        .arg("--python-exit-code")
        .arg("1")
        .arg("--python-expr")
        .arg(EXPORT)
        .arg("--")
        .arg(out)
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashing up from the editor.
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("Blender ({}): {e}", blender.display()))?;
    if output.status.success() && out.is_file() {
        return Ok(());
    }
    // What Blender said last: the reason, usually.
    let text = String::from_utf8_lossy(&output.stderr).into_owned()
        + &String::from_utf8_lossy(&output.stdout);
    let last: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .rev()
        .take(4)
        .collect();
    Err(format!(
        "Blender couldn't export it: {}",
        last.into_iter().rev().collect::<Vec<_>>().join(" / ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions_come_first() {
        let mut v = [
            PathBuf::from("Blender 4.2"),
            PathBuf::from("Blender 5.1"),
            PathBuf::from("Blender 4.10"),
        ];
        v.sort_by_key(|p| std::cmp::Reverse(version_of(p)));
        assert_eq!(v[0], PathBuf::from("Blender 5.1"));
        assert_eq!(v[1], PathBuf::from("Blender 4.10"));
    }

    /// With Blender installed, a .blend it saved comes in as a model, with its light. Skipped
    /// without Blender.
    #[test]
    fn blend_files_import_through_blender() {
        let Some(blender) = find() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("umbara-blend-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let blend = dir.join("scene.blend");
        // A file as an artist would make it: the default scene (a cube, a light, a camera),
        // the cube bevelled by a modifier.
        let make = format!(
            "import bpy\n\
             cube = bpy.data.objects['Cube']\n\
             cube.modifiers.new('Bevel', 'BEVEL')\n\
             bpy.ops.wm.save_as_mainfile(filepath=r'{}')",
            blend.display()
        );
        let made = std::process::Command::new(&blender)
            .args(["--background", "--factory-startup", "--python-expr", &make])
            .output();
        assert!(
            made.is_ok_and(|o| o.status.success()) && blend.is_file(),
            "saved"
        );
        let model = crate::import::load_model(&blend);
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err())
        };
        assert_eq!(model.meshes.len(), 1, "the cube");
        assert!(
            model.meshes[0].data.positions.len() > 24,
            "the bevel applied: {}",
            model.meshes[0].data.positions.len()
        );
        assert!(model.nodes.iter().any(|n| n.light.is_some()), "the light");
        assert!(model.nodes.iter().any(|n| n.camera.is_some()), "the camera");
    }

    /// How far a skinned model's meshes move when posed by its bones as they stand in the
    /// file (its rest pose): nothing, if bind matrices and bones agree.
    fn rest_pose_error(model: &crate::ModelData) -> f32 {
        pose_moves(model, None).0
    }

    /// Skins `model`'s meshes with its bones as they stand, or at the last keys of animation
    /// `anim`: how far the most moved vertex went, and how far the most moved of those below
    /// y = 0.9 went.
    fn pose_moves(model: &crate::ModelData, anim: Option<usize>) -> (f32, f32) {
        use glam::{Mat4, Quat, Vec3};
        let mut nodes: Vec<(Vec3, Quat, Vec3)> = model
            .nodes
            .iter()
            .map(|n| (n.position, n.rotation, n.scale))
            .collect();
        if let Some(a) = anim {
            for c in &model.animations[a].channels {
                let Some(v) = c.values.last() else { continue };
                let n = &mut nodes[c.node];
                match c.property {
                    crate::ChannelProperty::Translation => n.0 = Vec3::new(v[0], v[1], v[2]),
                    crate::ChannelProperty::Rotation => n.1 = Quat::from_array(*v).normalize(),
                    crate::ChannelProperty::Scale => n.2 = Vec3::new(v[0], v[1], v[2]),
                    crate::ChannelProperty::Weight(_) => {}
                }
            }
        }
        let mut parent = vec![None; model.nodes.len()];
        for (i, n) in model.nodes.iter().enumerate() {
            for &c in &n.children {
                parent[c] = Some(i);
            }
        }
        let global = |mut i: usize| {
            let mut m = Mat4::IDENTITY;
            loop {
                let (t, r, sc) = nodes[i];
                m = Mat4::from_scale_rotation_translation(sc, r, t) * m;
                match parent[i] {
                    Some(p) => i = p,
                    None => return m,
                }
            }
        };
        let (mut worst, mut low) = (0.0f32, 0.0f32);
        for node in &model.nodes {
            let Some(s) = node.skin else { continue };
            let skin = &model.skins[s];
            let at = model
                .nodes
                .iter()
                .position(|n| std::ptr::eq(n, node))
                .unwrap_or(0);
            // Measured in the world (meshes may be in other units, scaled by their node).
            let to_world = global(at);
            let to_mesh = to_world.inverse();
            let matrices: Vec<Mat4> = skin
                .joints
                .iter()
                .zip(&skin.inverse_bind)
                .map(|(&j, ib)| to_mesh * global(j) * *ib)
                .collect();
            for &m in &node.meshes {
                let d = &model.meshes[m].data;
                let mut posed = crate::MeshData::default();
                d.skin_into(&matrices, &mut posed);
                for (a, b) in d.positions.iter().zip(&posed.positions) {
                    let a = to_world.transform_point3(Vec3::from(*a));
                    let b = to_world.transform_point3(Vec3::from(*b));
                    let moved = a.distance(b);
                    worst = worst.max(moved);
                    if a.y < 0.9 {
                        low = low.max(moved);
                    }
                }
            }
        }
        (worst, low)
    }

    /// An FBX's metal, roughness and see-through material, and its spot light and camera,
    /// come in (exported by Blender). Skipped without Blender.
    #[test]
    fn fbx_materials_lights_and_cameras_come_in() {
        let Some(blender) = find() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("umbara-fbxlook-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let fbx = dir.join("look.fbx");
        let make = format!(
            "import bpy, math\n\
             bpy.ops.wm.read_factory_settings(use_empty=True)\n\
             bpy.ops.mesh.primitive_cube_add()\n\
             cube = bpy.context.object\n\
             mat = bpy.data.materials.new('Shiny')\n\
             mat.use_nodes = True\n\
             bsdf = mat.node_tree.nodes['Principled BSDF']\n\
             bsdf.inputs['Metallic'].default_value = 0.8\n\
             bsdf.inputs['Roughness'].default_value = 0.25\n\
             bsdf.inputs['Alpha'].default_value = 0.5\n\
             cube.data.materials.append(mat)\n\
             bpy.ops.object.light_add(type='SPOT', location=(0, 0, 5))\n\
             bpy.context.object.data.spot_size = math.radians(60)\n\
             bpy.ops.object.camera_add(location=(0, -5, 0))\n\
             bpy.ops.export_scene.fbx(filepath=r'{}', object_types={{'MESH', 'LIGHT', 'CAMERA'}})",
            fbx.display()
        );
        let made = std::process::Command::new(&blender)
            .args(["--background", "--factory-startup", "--python-expr", &make])
            .output();
        assert!(made.is_ok_and(|o| o.status.success()), "made");
        let model = crate::import::load_model(&fbx);
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err())
        };
        let m = &model.meshes[0].material;
        assert!(m.metallic > 0.5, "metal: {m:?}");
        assert!(m.roughness < 0.5, "smooth: {m:?}");
        assert_eq!(m.surface, crate::SurfaceMode::Transparent, "{m:?}");
        let light = model.nodes.iter().find_map(|n| n.light);
        let Some(light) = light else {
            unreachable!(
                "a light: {:?}",
                model.nodes.iter().map(|n| &n.name).collect::<Vec<_>>()
            )
        };
        assert_eq!(light.kind, crate::ModelLightKind::Spot);
        assert!(
            (light.outer_cone.to_degrees() - 30.0).abs() < 1.0,
            "{light:?}"
        );
        assert!(model.nodes.iter().any(|n| n.camera.is_some()), "a camera");
    }

    /// A rigged character as Blender makes one (an armature of two bones, a mesh weighted to
    /// them, a bend keyframed), saved as .blend and exported as FBX: both come in skinned and
    /// animated, standing as they were made. Skipped without Blender.
    #[test]
    fn rigged_characters_import_from_blend_and_fbx() {
        let Some(blender) = find() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("umbara-rig-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (blend, fbx) = (dir.join("rig.blend"), dir.join("rig.fbx"));
        let make = format!(
            "import bpy, math\n\
             bpy.ops.wm.read_factory_settings(use_empty=True)\n\
             bpy.ops.mesh.primitive_cylinder_add(radius=0.2, depth=2, location=(0, 0, 1))\n\
             mesh = bpy.context.object\n\
             bpy.ops.object.armature_add(location=(0, 0, 0))\n\
             arm = bpy.context.object\n\
             bpy.ops.object.mode_set(mode='EDIT')\n\
             b = arm.data.edit_bones[0]\n\
             b.head = (0, 0, 0)\n\
             b.tail = (0, 0, 1)\n\
             c = arm.data.edit_bones.new('Tip')\n\
             c.head = (0, 0, 1)\n\
             c.tail = (0, 0, 2)\n\
             c.parent = b\n\
             bpy.ops.object.mode_set(mode='OBJECT')\n\
             mesh.select_set(True)\n\
             arm.select_set(True)\n\
             bpy.context.view_layer.objects.active = arm\n\
             bpy.ops.object.parent_set(type='ARMATURE_AUTO')\n\
             pb = arm.pose.bones['Tip']\n\
             pb.rotation_mode = 'XYZ'\n\
             pb.keyframe_insert('rotation_euler', frame=1)\n\
             pb.rotation_euler = (math.radians(90), 0, 0)\n\
             pb.keyframe_insert('rotation_euler', frame=24)\n\
             pb.rotation_euler = (0, 0, 0)\n\
             bpy.context.scene.frame_set(1)\n\
             bpy.ops.wm.save_as_mainfile(filepath=r'{}')\n\
             bpy.ops.export_scene.fbx(filepath=r'{}', bake_anim=True, add_leaf_bones=False)",
            blend.display(),
            fbx.display()
        );
        let made = std::process::Command::new(&blender)
            .args(["--background", "--factory-startup", "--python-expr", &make])
            .output();
        assert!(made.is_ok_and(|o| o.status.success()), "made");
        for path in [&blend, &fbx] {
            let model = crate::import::load_model(path);
            let Ok(model) = model else {
                unreachable!("{}: {:?}", path.display(), model.err())
            };
            let what = path.display();
            assert_eq!(model.skins.len(), 1, "{what}: a skeleton");
            assert!(model.meshes.iter().any(|m| m.data.is_skinned()), "{what}");
            assert!(!model.animations.is_empty(), "{what}: the bend");
            assert!(
                model.animations[0]
                    .channels
                    .iter()
                    .any(|c| c.property == crate::ChannelProperty::Rotation),
                "{what}"
            );
            let err = rest_pose_error(&model);
            assert!(err < 1e-3, "{what}: at rest, the mesh moved {err}");
            // Bent: the top swings round (the cylinder's top is a metre past the joint), the
            // bottom stays.
            let (top, bottom) = pose_moves(&model, Some(0));
            assert!(
                top > 0.9 && bottom < 0.05,
                "{what}: bent {top}, bottom {bottom}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
