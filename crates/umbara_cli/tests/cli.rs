//! The command line on a new project: made, checked, run with input played back, its
//! references found, and a broken asset reported where it's broken.

use std::process::Command;

fn cli(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_umbara-cli"))
        .args(args)
        .output();
    let Ok(out) = out else {
        unreachable!("umbara-cli runs")
    };
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn projects_are_made_checked_and_run() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    // A script on the cube, moving it while W is held.
    let script = dir.join("Demo/Assets/Scripts/Mover.luau");
    let _ = std::fs::write(
        &script,
        "local M = GameScript()\nfunction M:update(dt: number)\n    if Input.key(\"w\") then\n        self.transform:translate(vector.create(0, 0, -dt))\n    end\nend\nfunction M:start() print(\"ready\") end\nreturn M\n",
    );
    let (_, guid) = cli(&["guid", &project, "Scripts/Mover.luau"]);
    let guid = guid.trim().to_owned();
    assert_eq!(guid.len(), 32, "{guid}");
    let scene = dir.join("Demo/Assets/Scenes/Main.uscene");
    let text = std::fs::read_to_string(&scene).unwrap_or_default();
    let at = text.find("name: \"Cube\"").unwrap_or(0);
    let at = text[at..].find("components: [").map_or(0, |i| at + i + 13);
    let with = format!(
        "{}\n Scripts((slots: [(script: \"{guid}\", enabled: true, fields: [])])),{}",
        &text[..at],
        &text[at..]
    );
    let _ = std::fs::write(&scene, with);
    let (code, out) = cli(&["check", &project, "--no-types"]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = cli(&[
        "run",
        &project,
        "Main",
        "--seconds",
        "1",
        "--input",
        "w@0-0.5",
        "--watch",
        "Cube",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("info: ready"), "{out}");
    assert!(out.contains("Cube: position (0.00, 0.50, -0.5"), "{out}");
    let (_, out) = cli(&["refs", &project, "Scripts/Mover.luau"]);
    assert!(out.contains("Assets/Scenes/Main.uscene:"), "{out}");
    let (_, out) = cli(&["dump", &project]);
    assert!(
        out.contains("Cube (id") && out.contains("Mover.luau›"),
        "{out}"
    );
    // Broken: a material that doesn't parse, a reference to nothing.
    let _ = std::fs::write(dir.join("Demo/Assets/Materials/Bad.umat"), "(shader: \"x\"");
    // A synth with a mistake on its third line, and one playing a clip that isn't there.
    let _ = std::fs::write(
        dir.join("Demo/Assets/Hum.usynth"),
        "Synth(
    nodes: [
        (\"x\", Osc(wave: Sawtooth, freq: 100)),
    ],
    output: \"x\",
)
",
    );
    let _ = std::fs::write(
        dir.join("Demo/Assets/Loop.usynth"),
        "Synth(nodes: [(\"s\", Sample(clip: \"0123456789abcdef0123456789abcdee\"))], output: \"s\")",
    );
    let _ = std::fs::write(
        &scene,
        std::fs::read_to_string(&scene)
            .unwrap_or_default()
            .replace(&guid, "0123456789abcdef0123456789abcdef"),
    );
    let (code, out) = cli(&["check", &project, "--no-types"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Assets/Materials/Bad.umat:1: error"), "{out}");
    assert!(out.contains("Assets/Hum.usynth:3: error"), "{out}");
    assert!(
        out.contains("Assets/Loop.usynth") && out.contains("no audio clip"),
        "{out}"
    );
    assert!(
        out.contains("Main.uscene:") && out.contains("isn't an asset of the project"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A scene made, filled and changed from the command line, then the game built from it.
#[test]
fn scenes_are_edited_and_built() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-edit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let (code, out) = cli(&["new-scene", &project, "Scenes/Level.uscene"]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = cli(&["new-scene", &project, "Scenes/Level.uscene"]);
    assert_ne!(code, 0, "an existing scene is kept: {out}");
    let (code, out) = cli(&[
        "spawn",
        &project,
        "Level",
        "Wall",
        "--at",
        "1,0.5,-2",
        "--component",
        "Collider((size: (2, 1, 0.5)))",
        "--layer",
        "Water",
    ]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = cli(&["spawn", &project, "Level", "Brick", "--parent", "Wall"]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = cli(&[
        "set",
        &project,
        "Level",
        "Wall",
        "--rotation",
        "0,90,0",
        "--name",
        "Big Wall",
    ]);
    assert_eq!(code, 0, "{out}");
    let (_, out) = cli(&["dump", &project, "Level"]);
    assert!(
        out.contains("Big Wall (id") && out.contains("[layer 4]"),
        "{out}"
    );
    assert!(
        out.contains("position: (1, 0.5, -2), rotation: (0, 90, 0)"),
        "{out}"
    );
    assert!(out.contains("size:(2.0,1.0,0.5)"), "{out}");
    assert!(out.contains("  Brick (id"), "under the wall: {out}");
    let (code, out) = cli(&["set", &project, "Level", "Big Wall/Brick", "--delete"]);
    assert_eq!(code, 0, "{out}");
    let (_, out) = cli(&["dump", &project, "Level"]);
    assert!(!out.contains("Brick"), "{out}");
    let (code, out) = cli(&["check", &project, "--no-types"]);
    assert_eq!(code, 0, "{out}");
    // Layers 0–7 are the engine's: a name given to one is said to be dropped, and a command
    // naming it says where names go.
    let toml = dir.join("Demo/umbara.toml");
    let text = std::fs::read_to_string(&toml).unwrap_or_default();
    let named = text.replacen(
        "\"Water\",
    \"UI\",
    \"\",",
        "\"Water\",
    \"UI\",
    \"Cars\",",
        1,
    );
    assert_ne!(named, text, "{text}");
    let _ = std::fs::write(&toml, named);
    let (code, out) = cli(&["check", &project, "--no-types"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("umbara.toml: warning: layer 6 can't be named \"Cars\""),
        "{out}"
    );
    let (code, out) = cli(&["set", &project, "Level", "Big Wall", "--layer", "Cars"]);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("from 8 on"), "{out}");
    let _ = std::fs::write(&toml, text);

    // A shot is the game's first frames: the scripts have started (and said nothing).
    let _ = std::fs::write(
        dir.join("Demo/Assets/Scripts/Lift.luau"),
        "local L = GameScript()\nfunction L:start()\n    print(\"lifted\")\n    self.transform.position = vector.create(1, 2, -2)\nend\nreturn L\n",
    );
    let (code, out) = cli(&[
        "set",
        &project,
        "Level",
        "Big Wall",
        "--component",
        "Scripts((slots: [(script: \"path:Scripts/Lift.luau\", enabled: true, fields: [])]))",
    ]);
    assert_eq!(code, 0, "{out}");
    let shot = dir.join("shot.png");
    let (_, out) = cli(&[
        "shot",
        &project,
        "Level",
        "-o",
        &shot.to_string_lossy(),
        "--size",
        "64x36",
        "--dump",
    ]);
    assert!(out.contains("position: (1, 2, -2)"), "{out}");
    assert!(!out.contains("lifted"), "{out}");

    // Built: when there's a player beside the command line (there isn't for every test run).
    let to = dir.join("Build");
    let (code, out) = cli(&[
        "build",
        &project,
        "--scene",
        "Level",
        "--output",
        &to.to_string_lossy(),
    ]);
    if out.contains("There is no player") {
        assert_eq!(code, 1, "{out}");
    } else {
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("Scenes/Level.uscene"), "{out}");
        assert!(to.join("Demo.upak").is_file(), "{out}");
    }
    let (code, out) = cli(&["build", &project, "--platform", "amiga"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("no platform \"amiga\""), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A glTF of a node "Thing" with a triangle mesh under it for each of `parts`.
fn gltf(parts: &[&str]) -> String {
    let children: Vec<String> = (1..=parts.len()).map(|i| i.to_string()).collect();
    let nodes: Vec<String> = parts
        .iter()
        .map(|p| format!(r#"{{"name": "{p}", "mesh": 0}}"#))
        .collect();
    format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0]}}],
  "nodes": [{{"name": "Thing", "children": [{}]}}, {}],
  "meshes": [{{"name": "Tri", "primitives": [{{"attributes": {{"POSITION": 0}}}}]}}],
  "accessors": [{{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}}],
  "bufferViews": [{{"buffer": 0, "byteLength": 36}}],
  "buffers": [{{"byteLength": 36, "uri": "data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA"}}]
}}"#,
        children.join(", "),
        nodes.join(", ")
    )
}

/// A placed model follows its file when it's edited, keeping what was changed in it.
#[test]
fn placed_models_follow_their_file() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-model-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let model = dir.join("Demo/Assets/Models/Thing.gltf");
    let _ = std::fs::create_dir_all(dir.join("Demo/Assets/Models"));
    assert!(std::fs::write(&model, gltf(&["Body", "Arm"])).is_ok());
    let (code, out) = cli(&[
        "place",
        &project,
        "Main",
        "Models/Thing.gltf",
        "--name",
        "T",
    ]);
    assert_eq!(code, 0, "{out}");
    // Changed in the scene: the arm switched off, the body on another layer.
    let (code, out) = cli(&["set", &project, "Main", "T/Thing/Arm", "--active", "false"]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = cli(&["set", &project, "Main", "T/Thing/Body", "--layer", "Water"]);
    assert_eq!(code, 0, "{out}");
    let (_, out) = cli(&["dump", &project, "Main"]);
    assert!(out.contains("overrides:[\"active\"]"), "{out}");
    // The file edited: a part added in front, the others the other way round.
    assert!(std::fs::write(&model, gltf(&["Hat", "Arm", "Body"])).is_ok());
    let (code, out) = cli(&["sync", &project]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("updated Assets/Scenes/Main.uscene"), "{out}");
    let (_, out) = cli(&["dump", &project, "Main"]);
    assert!(out.contains("Hat (id"), "the new part: {out}");
    assert!(
        out.contains("Arm (id") && out.contains("[inactive]"),
        "{out}"
    );
    assert!(
        out.contains("Body (id") && out.contains("[layer 4]"),
        "{out}"
    );
    let (_, out) = cli(&["sync", &project]);
    assert!(out.contains("up to date"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A model's impostor from the command line: a prefab beside it (when there's a GPU).
#[test]
fn impostors_are_made_from_the_command_line() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-impostor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let _ = std::fs::create_dir_all(dir.join("Demo/Assets/Models"));
    let model = dir.join("Demo/Assets/Models/Thing.gltf");
    assert!(std::fs::write(&model, gltf(&["Body", "Arm"])).is_ok());
    let (code, out) = cli(&["impostor", &project, "Models/Nope.gltf"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("isn't an asset"), "{out}");
    let (code, out) = cli(&[
        "impostor",
        &project,
        "Models/Thing.gltf",
        "--latitudes",
        "lots",
    ]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("isn't a number"), "{out}");
    let (code, out) = cli(&[
        "impostor",
        &project,
        "Models/Thing.gltf",
        "--resolution",
        "256",
        "--latitudes",
        "3",
        "--longitudes",
        "4",
    ]);
    if !out.contains("no GPU") {
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("12 views"), "{out}");
        assert!(
            dir.join("Demo/Assets/Models/Thing Impostor.uprefab")
                .is_file()
        );
        let (code, out) = cli(&["place", &project, "Main", "Models/Thing Impostor.uprefab"]);
        assert_eq!(code, 0, "{out}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Import settings from the command line: a model turned and a part hidden, as placed.
#[test]
fn models_are_imported_as_the_command_line_says() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let _ = std::fs::create_dir_all(dir.join("Demo/Assets/Models"));
    assert!(
        std::fs::write(
            dir.join("Demo/Assets/Models/Thing.gltf"),
            gltf(&["Body", "Spare"])
        )
        .is_ok()
    );
    let (code, out) = cli(&[
        "import",
        &project,
        "Models/Thing.gltf",
        "--forward",
        "+Z",
        "--hide",
        "Thing/Spare",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("forward +Z") && out.contains("hidden Thing/Spare"),
        "{out}"
    );
    let (_, out) = cli(&["info", &project, "Models/Thing.gltf"]);
    assert!(
        out.contains("part Thing/Spare (hidden)") && out.contains("part Thing/Body\n"),
        "{out}"
    );
    let (code, out) = cli(&["place", &project, "Main", "Models/Thing.gltf"]);
    assert_eq!(code, 0, "{out}");
    let (_, out) = cli(&["dump", &project, "Main"]);
    assert!(
        out.contains("Spare (id") && out.contains("[inactive]"),
        "{out}"
    );
    // Turned round: the model's top looks the other way.
    assert!(
        out.contains("rotation: (0, 180, 0)")
            || out.contains("rotation: (-0, 180, 0)")
            || out.contains("rotation: (0, -180, 0)"),
        "{out}"
    );
    let (code, out) = cli(&["import", &project, "Models/Thing.gltf", "--forward", "up"]);
    assert_eq!(code, 1, "{out}");
    // A material of the project in place of one of the model's.
    let _ = std::fs::create_dir_all(dir.join("Demo/Assets/Materials"));
    assert!(
        std::fs::write(
            dir.join("Demo/Assets/Materials/Car.umat"),
            "(shader: \"builtin:lit\")"
        )
        .is_ok()
    );
    let (code, out) = cli(&[
        "import",
        &project,
        "Models/Thing.gltf",
        "--material",
        "Paint=Materials/Car.umat",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("material Paint -> ") && out.contains("Car.umat"),
        "{out}"
    );
    let (code, out) = cli(&[
        "import",
        &project,
        "Models/Thing.gltf",
        "--material",
        "Paint=",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("material Paint"), "{out}");
    let (code, out) = cli(&[
        "import",
        &project,
        "Models/Thing.gltf",
        "--material",
        "Paint=Models/Thing.gltf",
    ]);
    assert_eq!(code, 1, "only materials: {out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Many changes in one go: a batch file spawns, changes, makes a prefab and places it, and
/// sets the scene's fog, saved once; a batch with a bad line saves nothing.
#[test]
fn batches_change_a_scene_at_once() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-batch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let batch = dir.join("level.txt");
    let _ = std::fs::write(
        &batch,
        r#"# The wall, a brick on it, as a prefab placed twice.
spawn Wall --at 1,0.5,-2 --component 'Collider((size: (2, 1, 0.5)))'
spawn "Top Brick" --parent Wall --at 0,1,0
set Wall --rotation 0,90,0
prefab Wall --path Prefabs/Wall.uprefab
place Prefabs/Wall.uprefab --name "Wall 2" --at 5,0.5,-2
scene --lighting '(fog: true, fog_density: 0.05)'
"#,
    );
    let (code, out) = cli(&["batch", &project, "Main", &batch.to_string_lossy()]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("made Assets/Prefabs/Wall.uprefab") && out.contains("(6 changes)"),
        "{out}"
    );
    assert!(dir.join("Demo/Assets/Prefabs/Wall.uprefab").is_file());
    let (_, out) = cli(&["dump", &project, "Main"]);
    assert!(
        out.contains("Wall 2 (id") && out.contains("Top Brick (id"),
        "{out}"
    );
    assert!(
        out.matches("Top Brick (id").count() == 2,
        "in both walls: {out}"
    );
    let text =
        std::fs::read_to_string(dir.join("Demo/Assets/Scenes/Main.uscene")).unwrap_or_default();
    assert!(
        text.contains("fog: true") && text.contains("fog_density: 0.05"),
        "{text}"
    );
    assert!(
        text.contains("ambient_intensity: 1.0"),
        "the rest kept: {text}"
    );
    let (code, out) = cli(&["check", &project, "--no-types"]);
    assert_eq!(code, 0, "{out}");
    // A bad line: nothing saved.
    let _ = std::fs::write(&batch, "spawn Lamp\nset Nobody --at 0,0,0\n");
    let (code, out) = cli(&["batch", &project, "Main", &batch.to_string_lossy()]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("line 2") && out.contains("nothing saved"),
        "{out}"
    );
    let (_, out) = cli(&["dump", &project, "Main"]);
    assert!(!out.contains("Lamp"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A shot of the interface alone, of a copy of the scene changed first (a canvas with a red
/// bar on its left and a line on its right), at two sizes: a PNG each, the bar and the line
/// where their anchors put them; the scene's file as it was.
#[test]
fn shots_show_an_edited_copy_of_the_interface() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-uishot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let scene_file = dir.join("Demo/Assets/Scenes/Main.uscene");
    let before = std::fs::read_to_string(&scene_file).unwrap_or_default();
    let edits = dir.join("hud.txt");
    let _ = std::fs::write(
        &edits,
        r#"spawn HUD --component 'Canvas((render_mode: Screen, scale_mode: ScaleWithScreenSize, reference_width: 64.0, reference_height: 36.0))'
spawn Bar --parent HUD --component 'UiRect((anchor_min: (0.0, 0.0), anchor_max: (0.5, 1.0), pivot: (0.5, 0.5), position: (0.0, 0.0), size: (0.0, 0.0)))' --component 'UiImage((color: (r: 1.0, g: 0.0, b: 0.0, a: 1.0)))'
spawn Graph --parent HUD --component 'UiRect((anchor_min: (0.5, 0.0), anchor_max: (1.0, 1.0), pivot: (0.5, 0.5), position: (0.0, 0.0), size: (0.0, 0.0)))' --component 'UiLine((points: [(0.0, 0.5), (1.0, 0.5)], width: 4.0, color: (r: 1.0, g: 1.0, b: 1.0, a: 1.0)))'
"#,
    );
    let shot = dir.join("hud.png");
    let (code, out) = cli(&[
        "shot",
        &project,
        "Main",
        "-o",
        &shot.to_string_lossy(),
        "--size",
        "64x36,128x72",
        "--edit",
        &edits.to_string_lossy(),
        "--ui-only",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("edit: spawned Bar"), "{out}");
    for (w, h) in [(64usize, 36usize), (128, 72)] {
        let file = dir.join(format!("hud-{w}x{h}.png"));
        let img = std::fs::read(&file)
            .map_err(|e| e.to_string())
            .and_then(|b| umbara_assets::pak::decode_image(&b));
        let Ok(img) = img else {
            unreachable!("{}: {:?}", file.display(), img.err())
        };
        assert_eq!((img.width as usize, img.height as usize), (w, h));
        let px = |x: usize, y: usize| {
            let i = (y * w + x) * 4;
            [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
        };
        let bar = px(w / 4, h / 4);
        assert!(bar[0] > 200 && bar[1] < 40, "the bar on the left: {bar:?}");
        let line = px(w * 3 / 4, h / 2);
        assert!(
            line.iter().all(|&c| c > 200),
            "the line across the right: {line:?}"
        );
        let grey = px(w * 3 / 4, h / 8);
        assert!(
            grey[0] < 150 && (grey[0] as i32 - grey[2] as i32).abs() < 20,
            "grey behind: {grey:?}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(&scene_file).unwrap_or_default(),
        before,
        "the scene's file untouched"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A package made from one project's material (with its texture) and imported into another:
/// listed there, its files in place.
#[test]
fn packages_go_from_project_to_project() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-pkg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    for name in ["From", "Into"] {
        let (code, out) = cli(&["new", &parent, name]);
        assert_eq!(code, 0, "{out}");
    }
    let from = dir.join("From").to_string_lossy().into_owned();
    let into = dir.join("Into").to_string_lossy().into_owned();
    // A 1×1 PNG.
    const PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 96, 248, 95, 15,
        0, 2, 135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let tex = umbara_assets::write_new_asset(&dir.join("From/Assets/Moss/Moss.png"), PNG);
    let Ok(tex) = tex else { unreachable!() };
    let mat = format!("(shader: \"builtin:standard\", textures: {{\"albedo\": \"{tex}\"}})");
    let _ = umbara_assets::write_new_asset(&dir.join("From/Assets/Moss/Moss.umat"), mat);
    let file = dir.join("Moss.umbarapkg").to_string_lossy().into_owned();
    let icon = dir
        .join("From/Assets/Moss/Moss.png")
        .to_string_lossy()
        .into_owned();
    let (code, out) = cli(&[
        "package",
        "export",
        &from,
        "Moss/Moss.umat",
        "-o",
        &file,
        "--name",
        "Moss",
        "--author",
        "Tester",
        "--version",
        "1.1.0",
        "--icon",
        &icon,
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Assets/Moss/Moss.png"),
        "its texture too: {out}"
    );
    let (code, out) = cli(&["package", "import", &into, &file, "--plan"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Assets/Moss/Moss.umat: new"), "{out}");
    let (code, out) = cli(&["package", "import", &into, &file]);
    assert_eq!(code, 0, "{out}");
    assert!(dir.join("Into/Assets/Moss/Moss.png.meta").is_file());
    assert!(dir.join("Into/Packages/Moss/icon.png").is_file());
    let (code, out) = cli(&["package", "list", &into]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Moss 1.1.0 by Tester (2 files)"), "{out}");
    let (code, out) = cli(&["check", &into]);
    assert!(code == 0 && out.contains("0 errors"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
