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
fn a_new_projects_agents_md_names_real_commands() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-agents-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (code, out) = cli(&["new", &dir.to_string_lossy(), "Demo"]);
    assert_eq!(code, 0, "{out}");
    let agents = std::fs::read_to_string(dir.join("Demo/AGENTS.md")).unwrap_or_default();
    let (_, help) = cli(&["help"]);
    // Every `umbara-cli <command>` it shows, and the scene commands it lists by name.
    let mut named: Vec<&str> = agents
        .split("umbara-cli ")
        .skip(1)
        .filter_map(|s| s.split([' ', '`', '\n']).next())
        .filter(|c| !c.is_empty() && *c != "help")
        .collect();
    let listed = agents
        .lines()
        .find(|l| l.starts_with("Scenes are changed with"))
        .unwrap_or_default();
    named.extend(listed.split('`').skip(1).step_by(2));
    assert!(named.len() >= 10, "{named:?}");
    for c in named {
        assert!(
            help.lines()
                .any(|l| l.trim_start().starts_with(&format!("{c} "))),
            "AGENTS.md names `umbara-cli {c}`, which isn't a command"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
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
    // Broken: a material that doesn't parse, a reference to nothing, a built-in shader
    // misspelt. (An empty shader is the standard one: fine.)
    let _ = std::fs::write(dir.join("Demo/Assets/Materials/Bad.umat"), "(shader: \"x\"");
    let _ = std::fs::write(
        dir.join("Demo/Assets/Materials/Typo.umat"),
        "(
    shader: \"builtin:standart\",
)",
    );
    let _ = std::fs::write(
        dir.join("Demo/Assets/Materials/Empty.umat"),
        "(shader: \"\")",
    );
    // A binding to a key there's none of.
    let _ = std::fs::write(
        dir.join("Demo/Assets/Settings/Typo.uinput"),
        "(maps: [(name: \"Play\", actions: [(name: \"Jump\", kind: Button, bindings: [(source: Control(\"<Keyboard>/spcae\"))])])])",
    );
    // A property the standard shader doesn't have: it does nothing (a warning).
    let _ = std::fs::write(
        dir.join("Demo/Assets/Materials/Colour.umat"),
        "(
    properties: {
        \"base_color\": Color((1.0, 0.0, 0.0, 1.0)),
        \"base_colour\": Color((0.0, 1.0, 0.0, 1.0)),
    },
)",
    );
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
    assert!(
        out.contains("Assets/Materials/Typo.umat:2: error: no built-in shader"),
        "{out}"
    );
    assert!(!out.contains("Empty.umat"), "{out}");
    assert!(
        out.contains("Assets/Materials/Colour.umat:4: warning: \"base_colour\" isn't a property of its shader"),
        "{out}"
    );
    assert!(!out.contains("\"base_color\" isn't"), "{out}");
    assert!(
        out.contains("Typo.uinput:1: error: Play/Jump: there's no control \"<Keyboard>/spcae\""),
        "{out}"
    );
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
    assert!(
        out.contains("Level.uscene: Main Camera, Directional Light") && out.contains("Ground"),
        "{out}"
    );
    let (code, out) = cli(&["new-scene", &project, "Scenes/Level.uscene"]);
    assert_ne!(code, 0, "an existing scene is kept: {out}");
    let (code, out) = cli(&["new-scene", &project, "Scenes/Bare", "--empty"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Post Process Volume") && !out.contains("Ground") && !out.contains("Cube"),
        "{out}"
    );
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

/// Ground from the command line: a terrain made from a heightmap and a splat map, with its
/// layers; changed again in place (its file, its GUID kept); the project still checks.
#[test]
fn terrains_are_made_from_the_command_line() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-terrain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    // A ramp along x, as 16-bit RAW heights, 33 a side.
    let raw: Vec<u8> = (0..33 * 33)
        .flat_map(|i| (((i % 33) as f32 / 32.0 * 65535.0) as u16).to_le_bytes())
        .collect();
    let heights = dir.join("ramp.raw");
    assert!(std::fs::write(&heights, raw).is_ok());
    // The second layer everywhere.
    let splat = umbara_assets::ImageData {
        width: 8,
        height: 8,
        rgba: [0, 255, 0, 0].repeat(64),
        bc: None,
        hdr: Vec::new(),
    };
    let Ok(png) = umbara_assets::pak::encode_png(&splat) else {
        unreachable!("a PNG")
    };
    let splat_path = dir.join("splat.png");
    assert!(std::fs::write(&splat_path, png).is_ok());
    let (code, out) = cli(&[
        "terrain",
        &project,
        "Main",
        "Hills",
        "--at",
        "-50,0,-50",
        "--size",
        "100,20,100",
        "--resolution",
        "65",
        "--heightmap",
        &heights.to_string_lossy(),
        "--splat",
        &splat_path.to_string_lossy(),
        "--layers",
        r#"[(name: "Grass", tile_size: 6), (name: "Rock", tile_size: 4)]"#,
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Assets/Terrains/Hills.uterrain")
            && out.contains("100 x 100 m, 20 m high, 65 heights a side, layers Grass, Rock")
            && out.contains("heights from"),
        "{out}"
    );
    let file = dir.join("Demo/Assets/Terrains/Hills.uterrain");
    let read = || {
        let bytes = std::fs::read(&file).unwrap_or_default();
        umbara_scene::terrain::TerrainData::from_bytes(&bytes)
    };
    let Ok(data) = read() else {
        unreachable!("the data reads")
    };
    // The ramp: low at x = 0, the full height at the far side.
    assert!(data.height(0, 10).abs() < 0.01 && (data.height(64, 10) - 20.0).abs() < 0.01);
    assert_eq!(data.splat_resolution, 8);
    assert!(data.weights(glam::Vec2::new(50.0, 50.0))[1] > 0.99);
    let (_, dump) = cli(&["dump", &project, "Main"]);
    assert!(
        dump.contains("Hills") && dump.contains("Terrain("),
        "{dump}"
    );
    let guid = std::fs::read_to_string(dir.join("Demo/Assets/Terrains/Hills.uterrain.meta"))
        .unwrap_or_default();
    // Changed again: taller, over the same file.
    let (code, out) = cli(&["terrain", &project, "Main", "Hills", "--size", "100,40,100"]);
    assert_eq!(code, 0, "{out}");
    assert!(read().is_ok_and(|d| (d.height(64, 10) - 20.0).abs() < 0.01 && d.size.y == 40.0));
    let again = std::fs::read_to_string(dir.join("Demo/Assets/Terrains/Hills.uterrain.meta"))
        .unwrap_or_default();
    assert_eq!(guid, again);
    let (code, out) = cli(&["terrain", &project, "Main", "Hills", "--resolution", "100"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("a power of two plus one"), "{out}");
    let (code, out) = cli(&["check", &project, "--no-types"]);
    assert_eq!(code, 0, "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A model saved away from its origin: `place` says so, and Root At Origin puts it there
/// (the placed instance follows).
#[test]
fn models_saved_away_from_their_origin_are_put_on_it() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-origin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let _ = std::fs::create_dir_all(dir.join("Demo/Assets/Models"));
    let far = gltf(&["Body"]).replace(
        r#"{"name": "Thing", "children""#,
        r#"{"name": "Thing", "translation": [20, 0, 0], "children""#,
    );
    assert!(std::fs::write(dir.join("Demo/Assets/Models/Thing.gltf"), far).is_ok());
    let (code, out) = cli(&["place", &project, "Main", "Models/Thing.gltf"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("note: its top node stands at (20.00, 0.00, 0.00)")
            && out.contains("--root-at-origin true"),
        "{out}"
    );
    let (_, out) = cli(&["dump", &project, "Main"]);
    assert!(out.contains("Transform(position: (20, 0, 0)"), "{out}");
    let (code, out) = cli(&[
        "import",
        &project,
        "Models/Thing.gltf",
        "--root-at-origin",
        "true",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("root at origin true"), "{out}");
    let (code, out) = cli(&["sync", &project]);
    assert_eq!(code, 0, "{out}");
    let (_, out) = cli(&["dump", &project, "Main"]);
    assert!(
        !out.contains("Transform(position: (20, 0, 0)"),
        "moved: {out}"
    );
    let (code, out) = cli(&["place", &project, "Main", "Models/Thing.gltf"]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("note:"), "nothing to say now: {out}");
    let _ = std::fs::remove_dir_all(&dir);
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
    // A part's mesh at a level of detail is a mesh of the model; a level after anything
    // else, or not a number, isn't.
    let scene = dir.join("Demo/Assets/Scenes/Main.uscene");
    let text = std::fs::read_to_string(&scene).unwrap_or_default();
    assert!(text.contains("#m0\""), "{text}");
    for (level, good) in [("@2", true), ("@far", false)] {
        let _ = std::fs::write(&scene, text.replacen("#m0\"", &format!("#m0{level}\""), 1));
        let (code, out) = cli(&["check", &project, "--no-types"]);
        assert_eq!(code == 0, good, "{level}: {out}");
        assert_eq!(out.contains("a level of detail"), !good, "{level}: {out}");
    }
    let _ = std::fs::write(&scene, text.replacen("#m0\"", "#t0@1\"", 1));
    let (code, out) = cli(&["check", &project, "--no-types"]);
    assert_eq!(code, 1, "{out}");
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
        // Made again with --replace: over the first, not beside it.
        let (code, out) = cli(&[
            "impostor",
            &project,
            "Models/Thing.gltf",
            "--resolution",
            "256",
            "--replace",
        ]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("Thing Impostor.uprefab"), "{out}");
        assert!(!dir.join("Demo/Assets/Models/Thing Impostor 1").exists());
        // An entity of a scene, as placed there: beside the scene, one latitude round.
        let (code, out) = cli(&[
            "place",
            &project,
            "Main",
            "Models/Thing.gltf",
            "--name",
            "Posed",
        ]);
        assert_eq!(code, 0, "{out}");
        let (code, out) = cli(&["impostor", &project, "Nobody", "--scene", "Main"]);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("no entity"), "{out}");
        let (code, out) = cli(&[
            "impostor",
            &project,
            "Posed",
            "--scene",
            "Main",
            "--resolution",
            "256",
            "--latitudes",
            "1",
            "--longitudes",
            "8",
        ]);
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("8 views") && out.contains("card"), "{out}");
        let scenes = dir.join("Demo/Assets/Scenes");
        assert!(scenes.join("Posed Impostor.uprefab").is_file(), "{out}");
        assert!(
            scenes.join("Posed Impostor/Impostor.umat").is_file(),
            "{out}"
        );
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
        out.contains("part Thing/Spare (hidden)")
            && out.contains("part Thing/Body\n")
            && out.contains("size (1.000, 1.000, 0.000)"),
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
    // Mistakes in switches, scales and clips are said, and nothing is changed.
    for bad in [
        ["--materials", "yes"],
        ["--root-at-origin", "1"],
        ["--scale", "0"],
        ["--clip", "Run=Walk:2-1"],
    ] {
        let (code, out) = cli(&["import", &project, "Models/Thing.gltf", bad[0], bad[1]]);
        assert_eq!(code, 1, "{bad:?}: {out}");
        assert!(out.contains(bad[0]), "{out}");
    }
    // New scenes go under Assets/, however they're named.
    let outside = dir.join("Demo/Outside.uscene");
    for name in ["../Outside", &outside.to_string_lossy()] {
        let (code, out) = cli(&["new-scene", &project, name]);
        assert_eq!(code, 1, "{name}: {out}");
        assert!(out.contains("isn't under"), "{out}");
    }
    assert!(!outside.exists());
    let (code, out) = cli(&["new-scene", &project, "Scenes/../Levels/One.USCENE"]);
    assert_eq!(code, 0, "{out}");
    assert!(dir.join("Demo/Assets/Levels/One.USCENE").is_file(), "{out}");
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
scene --realtime-gi '(enabled: true, spacing: 3.0)'
# Components taken off by the name a scene's file writes, or the one shown.
set Cube --remove MeshRenderer
set "Main Camera" --remove "Audio Listener"
"#,
    );
    let (code, out) = cli(&["batch", &project, "Main", &batch.to_string_lossy()]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("made Assets/Prefabs/Wall.uprefab") && out.contains("(9 changes)"),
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
    assert!(
        out.matches("MeshRenderer((").count() == 1 && !out.contains("AudioListener"),
        "the cube's renderer and the camera's listener gone: {out}"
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
    let gi = text.split("realtime_gi:").nth(1).unwrap_or_default();
    assert!(
        gi.contains("enabled: true") && gi.contains("spacing: 3.0") && gi.contains("smoothing"),
        "realtime GI on, its spacing set, the rest kept: {text}"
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

/// Probes baked from the command line: none to bake in a new scene; a reflection probe
/// spawned is baked into a `.uprobe` beside the scene (when there's a GPU), the probe pointed
/// at it, and a light probe group's light kept in it; `--clear` points the probe at nothing
/// again and empties the group.
#[test]
fn probes_are_baked_from_the_command_line() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-probes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let (code, out) = cli(&["probes", &project, "Main"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("no reflection probes or light probe groups to bake"),
        "{out}"
    );
    let (code, out) = cli(&[
        "spawn",
        &project,
        "Main",
        "Probe",
        "--at",
        "0,1,0",
        "--component",
        "ReflectionProbe((mode: Baked, size: (4.0, 4.0, 4.0)))",
    ]);
    assert_eq!(code, 0, "{out}");
    // A light probe group: 2 × 2 × 2 probes.
    let (code, out) = cli(&[
        "spawn",
        &project,
        "Main",
        "Probes",
        "--at",
        "0,1,0",
        "--component",
        "LightProbeGroup((size: (2.0, 2.0, 2.0), spacing: 2.0))",
    ]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = cli(&["probes", &project, "Main"]);
    if out.contains("no GPU") {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("baked 1 reflection probe into")
            && out.contains("baked 8 light probes in 1 light probe group"),
        "{out}"
    );
    let probes = dir.join("Demo/Assets/Scenes/Main Probes");
    let files: Vec<_> = std::fs::read_dir(&probes)
        .map(|d| d.flatten().map(|f| f.path()).collect())
        .unwrap_or_default();
    let Some(image) = files
        .iter()
        .find(|f| f.extension().is_some_and(|x| x == "uprobe"))
    else {
        unreachable!("a .uprobe in {}: {files:?}", probes.display())
    };
    let bytes = std::fs::read(image).unwrap_or_default();
    assert!(bytes.starts_with(b"UPRB"), "a baked probe");
    let scene_file = dir.join("Demo/Assets/Scenes/Main.uscene");
    let baked = |text: &str| -> String {
        text.split("baked: \"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap_or_default()
            .to_owned()
    };
    let text = std::fs::read_to_string(&scene_file).unwrap_or_default();
    assert_eq!(
        baked(&text).len(),
        32,
        "the probe points at its bake: {text}"
    );
    let grid = |text: &str| text.contains("baked_grid: (2, 2, 2)");
    assert!(grid(&text), "the group keeps its bake: {text}");
    let (code, out) = cli(&["check", &project, "--no-types"]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = cli(&["probes", &project, "Main", "--clear"]);
    assert_eq!(code, 0, "{out}");
    let text = std::fs::read_to_string(&scene_file).unwrap_or_default();
    assert_eq!(baked(&text), "", "cleared: {text}");
    assert!(!grid(&text), "the group emptied: {text}");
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

/// Frames recorded from a new project's scene: still, natively and without anti-aliasing,
/// they don't change at all; with the camera moving they do. The frames, the reference's,
/// the measures, the heat map, the sheet and the animation written.
#[test]
fn frames_are_recorded_and_measured() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-frames-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let still = dir.join("still");
    let (code, out) = cli(&[
        "frames",
        &project,
        "Main",
        "-o",
        &still.to_string_lossy(),
        "--frames",
        "5",
        "--warmup",
        "0.1",
        "--size",
        "64x36",
        "--scale",
        "1",
        "--aa",
        "none",
        "--reference",
        "2",
        "--sheet",
        "--anim",
        "--crop",
        "0,0,32,18",
    ]);
    assert_eq!(code, 0, "{out}");
    for file in [
        "frame_0000.png",
        "frame_0004.png",
        "reference_0004.png",
        "metrics.json",
        "flicker.png",
        "sheet.png",
        "anim.png",
    ] {
        assert!(still.join(file).is_file(), "{file}: {out}");
    }
    assert!(!still.join("frame_0005.png").exists(), "{out}");
    let row = |out: &str, region: &str| -> Vec<f64> {
        let line = out
            .lines()
            .find(|l| l.starts_with(&format!("{region:<12}")));
        let Some(line) = line else {
            unreachable!("no {region} row: {out}")
        };
        line[12..]
            .split_whitespace()
            .filter_map(|v| v.trim_end_matches('%').parse().ok())
            .collect()
    };
    let all = row(&out, "all");
    assert_eq!(
        (all[0], all[2]),
        (0.0, 0.0),
        "still: no flicker, no shimmer {out}"
    );
    assert!(all[5] > 10.0, "near its reference: {out}");
    let metrics = std::fs::read_to_string(still.join("metrics.json")).unwrap_or_default();
    assert!(metrics.contains("\"far edges\""), "{metrics}");

    let moving = dir.join("moving");
    let (code, out) = cli(&[
        "frames",
        &project,
        "Main",
        "-o",
        &moving.to_string_lossy(),
        "--frames",
        "5",
        "--warmup",
        "0.1",
        "--size",
        "64x36",
        "--aa",
        "taa",
        "--no-png",
        "--camera",
        "0:0,2,-8>0,0,0; 0.1:3,2,-8>0,0,0",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(row(&out, "all")[0] > 0.0, "moving: it changes {out}");
    assert!(!moving.join("frame_0000.png").exists(), "--no-png: {out}");
    assert!(moving.join("metrics.json").is_file(), "{out}");

    let (code, out) = cli(&["frames", &project, "Main", "--upscaler", "fsr"]);
    assert_ne!(code, 0, "{out}");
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

/// A whole game's package (`--project-settings`): a new project takes it whole, its scene and
/// settings in place of its own and its layers named; a project under way keeps its own
/// unless `--replace-conflicts` and `--project-settings` say otherwise.
#[test]
fn whole_games_are_packed_with_their_settings() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-game-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    for name in ["Game", "Fresh", "Busy", "Kit"] {
        let (code, out) = cli(&["new", &parent, name]);
        assert_eq!(code, 0, "{out}");
    }
    let game = dir.join("Game").to_string_lossy().into_owned();
    let toml = dir.join("Game/umbara.toml");
    let mut text = std::fs::read_to_string(&toml).unwrap_or_default();
    // Layer 8, the first of the project's own: the fourth unnamed (after 3, 6 and 7).
    let unnamed = "    \"\",\n";
    let Some((at, _)) = text.match_indices(unnamed).nth(3) else {
        unreachable!("{text}")
    };
    text.replace_range(at..at + unnamed.len(), "    \"Ball\",\n");
    let _ = std::fs::write(&toml, text);
    let _ = std::fs::write(dir.join("Game/Assets/Scripts/Ball.luau"), "return {}");
    let _ = std::fs::write(dir.join("Busy/Assets/Scripts/Mine.luau"), "return {}");
    let file = dir.join("Game.umbarapkg").to_string_lossy().into_owned();
    let (code, out) = cli(&[
        "package",
        "export",
        &game,
        "Scenes",
        "Scripts",
        "Settings",
        "-o",
        &file,
        "--name",
        "Game",
        "--project-settings",
    ]);
    assert_eq!(code, 0, "{out}");
    let layers = |p: &str| {
        let text = std::fs::read_to_string(dir.join(p).join("umbara.toml")).unwrap_or_default();
        text.contains("\"Ball\"")
    };
    assert!(layers("Game"), "the game names a layer");

    let fresh = dir.join("Fresh").to_string_lossy().into_owned();
    let (code, out) = cli(&["package", "import", &fresh, &file]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Assets/Scenes/Main.uscene: conflict: replaces the other asset"),
        "{out}"
    );
    assert!(out.contains("Project settings: applied"), "{out}");
    assert!(layers("Fresh"), "its layer named");
    let guid = |p: &str| {
        let meta = dir.join(p).join("Assets/Scenes/Main.uscene.meta");
        std::fs::read_to_string(meta).unwrap_or_default()
    };
    assert_eq!(guid("Fresh"), guid("Game"), "the game's scene");

    let busy = dir.join("Busy").to_string_lossy().into_owned();
    let (code, out) = cli(&["package", "import", &busy, &file]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("left alone (--replace-conflicts)"), "{out}");
    assert!(out.contains("Project settings: left alone"), "{out}");
    assert_ne!(guid("Busy"), guid("Game"), "its own scene kept");
    assert!(!layers("Busy"));
    let (code, out) = cli(&[
        "package",
        "import",
        &busy,
        &file,
        "--replace-conflicts",
        "--project-settings",
    ]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(guid("Busy"), guid("Game"), "replaced when asked");
    assert!(layers("Busy"));
    let (code, out) = cli(&["check", &busy]);
    assert!(code == 0 && out.contains("0 errors"), "{out}");

    // A package without a Main scene: the new project's own keeps its post-processing
    // profile, now the package's (at the same path).
    let settings = dir
        .join("Settings.umbarapkg")
        .to_string_lossy()
        .into_owned();
    let (code, out) = cli(&[
        "package", "export", &game, "Settings", "-o", &settings, "--name", "Settings",
    ]);
    assert_eq!(code, 0, "{out}");
    let kit = dir.join("Kit").to_string_lossy().into_owned();
    let (code, out) = cli(&["package", "import", &kit, &settings]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("Assets/Scenes/Main.uscene: refers to the package's assets"),
        "{out}"
    );
    let (code, out) = cli(&["check", &kit]);
    assert!(code == 0 && out.contains("0 errors"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn smoke_files_run_a_projects_own_tests() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (code, out) = cli(&["new", &dir.to_string_lossy(), "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo");
    let p = project.to_string_lossy().into_owned();
    let _ = std::fs::write(
        project.join("smoke.txt"),
        "# Checked, then played.\ncheck --no-types\nrun Main --seconds 1 --watch Cube\nexpect Cube: position\nnever error\n",
    );
    let (code, out) = cli(&["smoke", &p]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("ok    smoke.txt:2: check --no-types"), "{out}");
    assert!(out.ends_with("2 of 2 passed\n"), "{out}");
    // What isn't printed fails, saying why.
    let _ = std::fs::write(
        project.join("smoke.txt"),
        "run Main --seconds 1\nexpect the cube flew away\n",
    );
    let (code, out) = cli(&["smoke", &p]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("FAIL  smoke.txt:1: run Main --seconds 1"),
        "{out}"
    );
    assert!(out.contains("printed no \"the cube flew away\""), "{out}");
    let _ = std::fs::write(project.join("smoke.txt"), "play Main\n");
    let (code, out) = cli(&["smoke", &p]);
    assert_eq!(code, 2, "{out}");
    // Its commands run in the project's folder: the files they name are the project's, from
    // wherever the smoke is run.
    let _ = std::fs::create_dir_all(project.join("Shots"));
    let _ = std::fs::write(project.join("Shots/still.edit"), "# The scene as it is.\n");
    let _ = std::fs::write(
        project.join("smoke.txt"),
        "run Main --seconds 1 --edit Shots/still.edit\nnever error\n",
    );
    let (code, out) = cli(&["smoke", &p]);
    assert_eq!(code, 0, "{out}");
    assert!(out.ends_with("1 of 1 passed\n"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scenes_scripts_load_are_found_as_the_game_finds_them() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-load-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (code, out) = cli(&["new", &dir.to_string_lossy(), "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let (code, out) = cli(&["new-scene", &project, "Scenes/Other.uscene"]);
    assert_eq!(code, 0, "{out}");
    // A path and a name in the wrong case: the game finds neither. The name, exactly, it does.
    // One a frame (the last a frame asks for is the one loaded).
    let _ = std::fs::write(
        dir.join("Demo/Assets/Scripts/Go.luau"),
        "local G = GameScript()\nlocal names = { \"Scenes/Other.uscene\", \"other\", \"Other\" }\nlocal n = 0\nfunction G:update(dt: number)\n    n += 1\n    if names[n] then Scene.load(names[n]) end\nend\nreturn G\n",
    );
    let (code, out) = cli(&[
        "set",
        &project,
        "Main",
        "Cube",
        "--component",
        "Scripts((slots: [(script: \"path:Scripts/Go.luau\", enabled: true, fields: [])]))",
    ]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = cli(&["run", &project, "Main", "--seconds", "0.2"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("error: Scene.load: there is no scene \"Scenes/Other.uscene\""),
        "{out}"
    );
    assert!(
        out.contains("error: Scene.load: there is no scene \"other\""),
        "{out}"
    );
    assert!(out.contains("scene: Other"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A kit's tile as a glTF of its own (a 1 m square floor, 0.8 m wide, its mesh on its one
/// node, beside a .bin of its data), as model packs come.
fn tile_gltf(dir: &std::path::Path) {
    let w = 0.4_f32;
    let positions = [
        [-0.5, 0.0, -w],
        [0.5, 0.0, -w],
        [0.5, 0.0, w],
        [-0.5, 0.0, w],
    ];
    let mut bin: Vec<u8> = positions
        .iter()
        .flatten()
        .flat_map(|v: &f32| v.to_le_bytes())
        .collect();
    bin.extend([0u16, 2, 1, 0, 3, 2].iter().flat_map(|i| i.to_le_bytes()));
    assert!(std::fs::write(dir.join("Tile.bin"), &bin).is_ok());
    let gltf = format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0]}}],
  "nodes": [{{"name": "Tile", "mesh": 0}}],
  "meshes": [{{"name": "Tile", "primitives": [{{"attributes": {{"POSITION": 0}}, "indices": 1}}]}}],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [-0.5, 0, -{w}], "max": [0.5, 0, {w}]}},
    {{"bufferView": 1, "componentType": 5123, "count": 6, "type": "SCALAR"}}
  ],
  "bufferViews": [{{"buffer": 0, "byteLength": 48}}, {{"buffer": 0, "byteOffset": 48, "byteLength": 12}}],
  "buffers": [{{"byteLength": {}, "uri": "Tile.bin"}}]
}}"#,
        bin.len()
    );
    assert!(std::fs::write(dir.join("Tile.gltf"), gltf).is_ok());
}

/// A model pack's tiles placed end to end as the floor of a level (mesh colliders from their
/// meshes), and a ball rolled along them: it crosses every seam on top and goes on to the
/// last one, as the game would play it.
#[test]
fn kit_tiles_placed_end_to_end_carry_a_rolling_ball() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-kit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (code, out) = cli(&["new", &dir.to_string_lossy(), "Demo"]);
    assert_eq!(code, 0, "{out}");
    let root = dir.join("Demo");
    let project = root.to_string_lossy().into_owned();
    let models = root.join("Assets/Models");
    let _ = std::fs::create_dir_all(&models);
    tile_gltf(&models);
    let (code, out) = cli(&["info", &project, "Models/Tile.gltf"]);
    assert_eq!(code, 0, "{out}");
    for name in ["Ground", "Cube"] {
        let (code, out) = cli(&["set", &project, "Main", name, "--delete"]);
        assert_eq!(code, 0, "{out}");
    }
    for i in 0..5 {
        let (code, out) = cli(&[
            "place",
            &project,
            "Main",
            "Models/Tile.gltf",
            "--name",
            &format!("Tile {i}"),
            "--at",
            &format!("{i},0,0"),
        ]);
        assert_eq!(code, 0, "{out}");
    }
    // A mesh collider on a placed model's own entity: its mesh is on the one under it, so it
    // collides with nothing, and running says so.
    let (code, out) = cli(&[
        "set",
        &project,
        "Main",
        "Tile 0",
        "--component",
        "Collider((shape: Mesh))",
    ]);
    assert_eq!(code, 0, "{out}");
    let (_, out) = cli(&["run", &project, "Main", "--seconds", "0.1"]);
    assert!(
        out.contains("warning: Tile 0: its Collider (Mesh) has no mesh to be made from (a placed model's meshes are on the entities under it"),
        "{out}"
    );
    let (code, out) = cli(&["set", &project, "Main", "Tile 0", "--remove", "Collider"]);
    assert_eq!(code, 0, "{out}");
    for i in 0..5 {
        let (code, out) = cli(&[
            "set",
            &project,
            "Main",
            &format!("Tile {i}/Tile"),
            "--component",
            "Collider((shape: Mesh))",
        ]);
        assert_eq!(code, 0, "{out}");
    }
    // A ball pushed along them by its script.
    let _ = std::fs::write(
        root.join("Assets/Scripts/Push.luau"),
        "local Push = GameScript()\nfunction Push:start()\n    self.rigidbody.velocity = vector.create(2.5, 0, 0)\nend\nreturn Push\n",
    );
    let (_, guid) = cli(&["guid", &project, "Scripts/Push.luau"]);
    let (code, out) = cli(&[
        "spawn",
        &project,
        "Main",
        "Ball",
        "--at",
        "-0.3,0.1,0",
        "--component",
        "RigidBody((continuous: true))",
        "--component",
        "Collider((shape: Sphere, fit_to_mesh: false, radius: 0.1))",
        "--component",
        &format!(
            "Scripts((slots: [(script: \"{}\", enabled: true, fields: [])]))",
            guid.trim()
        ),
    ]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = cli(&[
        "run",
        &project,
        "Main",
        "--seconds",
        "1.6",
        "--watch",
        "Ball",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("warning"), "{out}");
    // Where it is each second: on the tiles (its centre 0.1 up), further on each time.
    let at: Vec<[f32; 3]> = out
        .lines()
        .filter_map(|l| l.split_once("Ball: position (")?.1.split_once(')'))
        .map(|(p, _)| {
            let v: Vec<f32> = p.split(", ").filter_map(|n| n.parse().ok()).collect();
            [v[0], v[1], v[2]]
        })
        .collect();
    assert_eq!(at.len(), 2, "{out}");
    for p in &at {
        assert!((p[1] - 0.1).abs() < 0.01, "on the tiles: {p:?}\n{out}");
    }
    // Pushed at 2.5 m/s, rolling at 5/7 of it once it grips (about 1.8 m/s): across two
    // seams in a second, a third by 1.6 s.
    assert!(
        at[0][0] > 1.3 && at[1][0] > 2.4 && at[1][0] < 3.5,
        "rolled on: {at:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Edits that fail leave no files behind: a batch's prefab and terrain are put back, a terrain
/// is refused in a run's copy of the scene. A broken scene elsewhere doesn't stop a sync or a
/// build of the others. Packages take files by their full path; the import cache names the
/// files a model was read from as the editor does (without Windows' `\?\`).
#[test]
fn failed_edits_leave_no_files_behind() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-undo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let parent = dir.to_string_lossy().into_owned();
    let (code, out) = cli(&["new", &parent, "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let assets = dir.join("Demo/Assets");
    let batch = dir.join("level.txt");
    let run_batch = |text: &str| {
        let _ = std::fs::write(&batch, text);
        cli(&["batch", &project, "Main", &batch.to_string_lossy()])
    };
    let (code, out) = run_batch(
        "spawn Wall\nprefab Wall --path Prefabs/Wall.uprefab\nterrain Hills --size 10,2,10\n\
         set Nobody --at 0,0,0\n",
    );
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("nothing saved"), "{out}");
    for f in ["Prefabs/Wall.uprefab", "Terrains/Hills.uterrain"] {
        assert!(!assets.join(f).exists(), "{f}: {out}");
        assert!(
            !assets.join(format!("{f}.meta")).exists(),
            "{f}.meta: {out}"
        );
    }
    // A terrain there already, changed by a batch that fails: as it was.
    let (code, out) = cli(&["terrain", &project, "Main", "Hills", "--size", "10,2,10"]);
    assert_eq!(code, 0, "{out}");
    let terrain = assets.join("Terrains/Hills.uterrain");
    let before = std::fs::read(&terrain).unwrap_or_default();
    assert!(!before.is_empty());
    let (code, out) = run_batch("terrain Hills --size 50,9,50\nset Nobody --at 0,0,0\n");
    assert_eq!(code, 1, "{out}");
    assert_eq!(std::fs::read(&terrain).unwrap_or_default(), before);
    // In a run's copy of the scene: refused, nothing written.
    let _ = std::fs::write(&batch, "terrain Dunes\n");
    let (code, out) = cli(&[
        "run",
        &project,
        "Main",
        "--seconds",
        "0",
        "--edit",
        &batch.to_string_lossy(),
    ]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("writes a file of its own"), "{out}");
    assert!(!assets.join("Terrains/Dunes.uterrain").exists(), "{out}");
    // A model read from a file beside it: the cache names it as the editor does.
    let _ = std::fs::create_dir_all(assets.join("Models"));
    let tri: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let _ = std::fs::write(assets.join("Models/tri.bin"), tri);
    let _ = std::fs::write(
        assets.join("Models/Tri.gltf"),
        gltf(&["Part"]).replace(
            "data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAA",
            "tri.bin",
        ),
    );
    let (code, out) = cli(&["place", &project, "Main", "Models/Tri.gltf"]);
    assert_eq!(code, 0, "{out}");
    let cached: Vec<Vec<u8>> = std::fs::read_dir(dir.join("Demo/Library/Imported"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "model"))
                .filter_map(|e| std::fs::read(e.path()).ok())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(cached.len(), 1);
    assert!(String::from_utf8_lossy(&cached[0]).contains("tri.bin\t"));
    assert!(
        !cached[0].windows(4).any(|w| w == br"\?\"),
        "no verbatim paths"
    );
    // A package of a file named by its full path.
    let moss = assets.join("Moss.umat");
    let made = umbara_assets::write_new_asset(&moss, "(shader: \"builtin:standard\")");
    assert!(made.is_ok());
    let pkg = dir.join("Moss.umbarapkg").to_string_lossy().into_owned();
    let (code, out) = cli(&[
        "package",
        "export",
        &project,
        &moss.to_string_lossy(),
        "-o",
        &pkg,
        "--name",
        "Moss",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Assets/Moss.umat"), "{out}");
    // A broken scene beside the others: said, the rest synced; a build gets past it.
    let _ = std::fs::write(assets.join("Scenes/Broken.uscene"), "(not a scene");
    let (code, out) = cli(&["sync", &project]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Broken.uscene"), "{out}");
    let (code, out) = cli(&["build", &project, "--platform", "amiga"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("warning: ") && out.contains("no platform \"amiga\""),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A generator script makes a model and a texture from code and saves them into the project:
/// they're checked, placed (its collider with it) and kept by GUID when made again.
#[test]
fn generators_make_models_from_code() {
    let dir = std::env::temp_dir().join(format!("umbara-cli-generate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (code, out) = cli(&["new", &dir.to_string_lossy(), "Demo"]);
    assert_eq!(code, 0, "{out}");
    let project = dir.join("Demo").to_string_lossy().into_owned();
    let gen_dir = dir.join("Demo/Source/Gen");
    let _ = std::fs::create_dir_all(&gen_dir);
    let _ = std::fs::write(
        gen_dir.join("Parts.luau"),
        r#"local Parts = {}
function Parts.ramp(length: number)
    return Mesh.sweep({ vector.create(-2, 0, 0), vector.create(2, 0, 0) }, { vector.zero, vector.create(0, length / 4, -length) })
end
return Parts
"#,
    );
    let _ = std::fs::write(
        gen_dir.join("Main.luau"),
        r#"local args = ...
local Parts = require("./Parts")
local length = tonumber(args.length) or 8
local ramp = Parts.ramp(length):unwrap_lightmap()
local guid = Model.save("Models/Ramp.glb", {
    { mesh = ramp, name = "Deck", material = { name = "Tarmac", color = Color(0.2, 0.2, 0.2) }, collider = "mesh" },
})
local t = Texture.create(8, 8)
t:fill(Color(1, 0, 1))
t:save("Textures/Pink.png")
print("ramp", length, #guid)
"#,
    );
    let (code, out) = cli(&[
        "generate",
        &project,
        "Source/Gen/Main.luau",
        "--arg",
        "length=12",
    ]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("info: ramp  12  32"), "{out}");
    let (_, guid) = cli(&["guid", &project, "Models/Ramp.glb"]);
    let guid = guid.trim().to_owned();
    assert_eq!(guid.len(), 32, "{guid}");
    let (code, out) = cli(&["info", &project, "Models/Ramp.glb"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Deck"), "{out}");
    let (code, out) = cli(&[
        "place",
        &project,
        "Main",
        "Models/Ramp.glb",
        "--name",
        "Ramp",
    ]);
    assert_eq!(code, 0, "{out}");
    let (_, dump) = cli(&["dump", &project, "Main"]);
    assert!(dump.contains("Deck") && dump.contains("Collider"), "{dump}");
    let (code, out) = cli(&["check", &project, "--no-types"]);
    assert_eq!(code, 0, "{out}");
    // Made again, it's the same asset.
    let (code, out) = cli(&["generate", &project, "Source/Gen/Main.luau"]);
    assert_eq!(code, 0, "{out}");
    let (_, again) = cli(&["guid", &project, "Models/Ramp.glb"]);
    assert_eq!(again.trim(), guid);
    // A script that fails says where, and exits 1.
    let _ = std::fs::write(gen_dir.join("Bad.luau"), "Model.save(\"../Out\", {})\n");
    let (code, out) = cli(&["generate", &project, "Source/Gen/Bad.luau"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("isn't a path under Assets"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
