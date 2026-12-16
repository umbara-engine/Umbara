//! A project built into a game, and the game played: what a player does with it, without the
//! window.

use std::path::{Path, PathBuf};

use umbara_assets::AssetDb;
use umbara_assets::pak::{GameManifest, Pak};
use umbara_runtime::Game;
use umbara_runtime::export::{self, Platform};
use umbara_scene::Scene;
use umbara_scene::components::{MeshRenderer, ScriptRef, ScriptSlot, Scripts, TextureRef};
use umbara_script::Input;

const SPINNER: &str = r#"--!strict
local Spinner = {}
Spinner.speed = 90.0

function Spinner:start()
    print("spinning " .. self.entity.name)
end

function Spinner:update(dt: number)
    self.transform:rotate(vector.create(0, self.speed * dt, 0))
end

return Spinner
"#;

/// A 2×2 PNG.
fn png() -> Vec<u8> {
    let img = umbara_assets::ImageData {
        width: 2,
        height: 2,
        rgba: [255, 0, 0, 255].repeat(4),
        bc: None,
        hdr: Vec::new(),
    };
    umbara_assets::pak::encode_png(&img).unwrap_or_default()
}

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("umbara-build-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(dir.join("Assets/Scenes"));
    let _ = std::fs::create_dir_all(dir.join("Assets/Scripts"));
    dir
}

/// A project with a scene whose cube spins and is textured; returns the scene's GUID.
fn project(dir: &Path, script: &str) -> (AssetDb, String) {
    let assets = dir.join("Assets");
    let _ = std::fs::write(assets.join("Scripts/Spinner.luau"), script);
    let _ = std::fs::write(assets.join("Textures.png"), png());
    let (db, _) = AssetDb::open(&assets);
    let guid = |p: &str| db.guid(&assets.join(p)).unwrap_or_default().to_owned();
    let (script, texture) = (guid("Scripts/Spinner.luau"), guid("Textures.png"));

    let mut scene = Scene::default_3d("Main");
    let Some(cube) = scene.find("Cube") else {
        unreachable!("the default scene has a cube");
    };
    scene.insert(
        cube,
        Scripts {
            slots: vec![ScriptSlot::new(ScriptRef::new(script))],
        },
    );
    scene.insert(
        cube,
        MeshRenderer {
            texture: TextureRef::new(texture),
            ..MeshRenderer::default()
        },
    );
    let _ = std::fs::write(
        assets.join("Scenes/Main.uscene"),
        scene.to_ron().unwrap_or_default(),
    );
    let (db, _) = AssetDb::open(&assets);
    let main = db
        .guid(&assets.join("Scenes/Main.uscene"))
        .unwrap_or_default()
        .to_owned();
    (db, main)
}

fn manifest(main_scene: &str) -> GameManifest {
    GameManifest {
        name: "Spin Game".to_owned(),
        main_scene: main_scene.to_owned(),
        ..Default::default()
    }
}

#[test]
fn a_built_game_plays_as_in_the_editor() {
    let dir = temp("play");
    let (db, main) = project(&dir, SPINNER);
    let pak = export::make_pak(&db, manifest(&main));
    let Ok(pak) = pak else {
        unreachable!("{:?}", pak.err());
    };
    let pak = Pak::from_bytes(pak.to_bytes());
    let Ok(pak) = pak else {
        unreachable!("{:?}", pak.err());
    };
    let game = Game::new(pak);
    let Ok(mut game) = game else {
        unreachable!("{:?}", game.err());
    };
    assert_eq!(game.name(), "Spin Game");
    assert_eq!(game.script_count(), 1);
    // Without the splash it starts as it is: no fade from black.
    assert!(
        game.ui_items([640, 360])
            .iter()
            .all(|i| i.entity != umbara_scene::Entity::DANGLING)
    );
    for _ in 0..30 {
        game.update(1.0 / 60.0, &Input::default());
    }
    let logs = game.take_logs();
    assert_eq!(
        logs.first().map(|l| l.text.as_str()),
        Some("spinning Cube"),
        "{logs:?}"
    );
    let Some(cube) = game.scene.find("Cube") else {
        unreachable!("the cube is still there");
    };
    let (yaw, _, _) = game
        .scene
        .transform(cube)
        .rotation
        .to_euler(glam::EulerRot::YXZ);
    assert!(
        (yaw.to_degrees() - 45.0).abs() < 0.1,
        "{}",
        yaw.to_degrees()
    );

    // Drawn through the scene's camera: the ground and the cube, the cube with its texture.
    let cams = game.frame([160, 90], 1.0 / 60.0);
    assert_eq!(cams.len(), 1);
    let items = &cams[0].items;
    assert_eq!(items.len(), 2);
    assert!(items.iter().any(|i| i.material.base_map.is_some()));
    assert!(cams[0].view.view_proj() != glam::Mat4::IDENTITY);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Behind the splash: the game starts empty, its first scene loading a little at a time
/// (its scripts not yet running); begun, it's in the scene as a plain start would be, coming
/// in from black over a quarter of a second (black over the whole screen, of no entity).
/// Its first update begins it too, if nothing did.
#[test]
fn the_first_scene_loads_behind_the_splash() {
    let dir = temp("behind");
    let (db, main) = project(&dir, SPINNER);
    let pak = export::make_pak(&db, manifest(&main));
    let Ok(pak) = pak else {
        unreachable!("{:?}", pak.err());
    };
    let open = || Pak::from_bytes(pak.to_bytes()).unwrap_or_else(|e| unreachable!("{e}"));
    let game = Game::new_loading(open());
    let Ok(mut game) = game else {
        unreachable!("{:?}", game.err());
    };
    assert!(game.scene.find("Cube").is_none(), "nothing yet");
    assert_eq!(game.script_count(), 0);
    let began = std::time::Instant::now();
    while !game.loaded() {
        let p = game.load_step(std::time::Duration::from_millis(2));
        assert!((0.0..=1.0).contains(&p));
        assert!(began.elapsed().as_secs() < 20, "it loads");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(game.scene.find("Cube").is_none(), "loaded, not begun");
    game.begin();
    assert!(game.scene.find("Cube").is_some(), "in the scene");
    assert_eq!(game.script_count(), 1);
    // The fade from black: over everything, gone after SPLASH_FADE.
    let black = |game: &mut Game| {
        let items = game.ui_items([640, 360]);
        items.last().and_then(|i| match &i.kind {
            umbara_runtime::ui::UiKind::Image { color, blocks, .. }
                if i.entity == umbara_scene::Entity::DANGLING =>
            {
                assert_eq!(i.rect.size(), egui::vec2(640.0, 360.0), "the whole screen");
                assert!(!blocks, "clicks go through");
                assert_eq!([color.r(), color.g(), color.b()], [0, 0, 0]);
                Some(color.a())
            }
            _ => None,
        })
    };
    assert_eq!(black(&mut game), Some(255), "black as the splash ended");
    game.update(0.1, &Input::default());
    let Some(half) = black(&mut game) else {
        unreachable!("still fading")
    };
    assert!((140..=165).contains(&half), "{half}");
    game.update(umbara_runtime::game::SPLASH_FADE, &Input::default());
    assert_eq!(black(&mut game), None, "faded in");
    for _ in 0..30 {
        game.update(1.0 / 60.0, &Input::default());
    }
    let logs = game.take_logs();
    assert_eq!(
        logs.first().map(|l| l.text.as_str()),
        Some("spinning Cube"),
        "{logs:?}"
    );
    // Nothing began it: its first update does.
    let game = Game::new_loading(open());
    let Ok(mut game) = game else {
        unreachable!("{:?}", game.err());
    };
    game.update(1.0 / 60.0, &Input::default());
    assert!(game.scene.find("Cube").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_script_stops_the_build_and_says_where() {
    let dir = temp("broken");
    let (db, main) = project(&dir, "local x = = 1\nreturn {}\n");
    let e = export::make_pak(&db, manifest(&main))
        .err()
        .unwrap_or_default();
    assert!(e.contains("Scripts/Spinner.luau"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_game_needs_its_first_scene() {
    let dir = temp("noscene");
    let (db, _) = project(&dir, SPINNER);
    assert!(export::make_pak(&db, manifest("not-a-scene")).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The graphics settings' default post-processing profile goes into the game, which uses it.
#[test]
fn the_default_post_profile_travels_with_the_game() {
    use umbara_scene::components::{PostProfile, PostProfileRef};
    use umbara_scene::settings::GraphicsSettings;
    let dir = temp("post");
    let (_, main) = project(&dir, SPINNER);
    let mut profile = PostProfile::default();
    profile.bloom.enabled = true;
    profile.bloom.intensity = 3.0;
    let Ok(guid) =
        umbara_assets::write_new_asset(&dir.join("Assets/Settings/Warm.upost"), profile.to_ron())
    else {
        unreachable!("written");
    };
    let (db, _) = AssetDb::open(&dir.join("Assets"));
    let mut m = manifest(&main);
    m.graphics = GraphicsSettings {
        post_profile: PostProfileRef::new(guid.clone()),
        ..Default::default()
    }
    .to_toml();
    let pak = export::make_pak(&db, m);
    let Ok(pak) = pak else {
        unreachable!("{:?}", pak.err());
    };
    let Ok(pak) = Pak::from_bytes(pak.to_bytes()) else {
        unreachable!("reads back");
    };
    assert!(
        pak.get(&format!("text/{guid}")).is_some(),
        "the profile is in the pak"
    );
    let Ok(mut game) = Game::new(pak) else {
        unreachable!("the game opens");
    };
    let cams = game.frame([160, 90], 1.0 / 60.0);
    assert_eq!(cams[0].view.post.bloom_intensity, 3.0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn each_platform_gets_its_layout_and_the_player_finds_its_pak() {
    let dir = temp("layout");
    let (db, main) = project(&dir, SPINNER);
    let template = dir.join("fake_player");
    let _ = std::fs::write(&template, b"player");
    // The web player: its WebAssembly, and the page and scripts beside it.
    let web = dir.join("web_template");
    let _ = std::fs::create_dir_all(&web);
    let web_template = web.join(Platform::Web.player_file());
    let _ = std::fs::write(&web_template, b"\0asm");
    for file in export::WEB_FILES {
        let _ = std::fs::write(web.join(file), "<title>{{NAME}}</title>");
    }
    for platform in Platform::ALL {
        let out = dir.join("Builds").join(platform.folder());
        let template = if platform == Platform::Web {
            &web_template
        } else {
            &template
        };
        // Its progress: every asset cooked, then the files written (most of the bar, then the
        // rest).
        let progress = export::Progress::default();
        assert_eq!(progress.stage(), export::Stage::Preparing);
        assert_eq!(progress.fraction(), 0.0);
        let built = export::export_with(&db, manifest(&main), platform, template, &out, &progress);
        let Ok(built) = built else {
            unreachable!("{platform:?}: {:?}", built.err());
        };
        let (done, total) = progress.get();
        assert!(total > 0 && done == total, "{done} of {total}");
        assert_eq!(progress.stage(), export::Stage::Writing);
        assert!((progress.fraction() - 0.95).abs() < 1e-6);
        assert!(built.exe.is_file(), "{platform:?}");
        assert!(built.pak_size > 0);
        // The report: every blob, the scene by its path, the total within the pak's size.
        let r = &built.report;
        assert!(
            r.entries
                .iter()
                .any(|e| e.kind == "scene" && e.path == "Scenes/Main.uscene")
        );
        assert!(r.entries.iter().any(|e| e.kind == "manifest"));
        assert!(r.total() > 0 && r.total() < built.pak_size);
        let lines = r.lines();
        assert!(lines[0].starts_with("The pak holds"), "{lines:?}");
        assert!(
            lines.iter().any(|l| l.contains("Scenes/Main.uscene")),
            "{lines:?}"
        );
        let found = export::pak_candidates(&built.exe)
            .into_iter()
            .find(|p| p.is_file());
        let same = found
            .and_then(|f| f.canonicalize().ok())
            .zip(built.pak.canonicalize().ok())
            .is_some_and(|(a, b)| a == b);
        assert!(
            same,
            "{platform:?}: the player finds {}",
            built.pak.display()
        );
        match platform {
            Platform::Windows => assert!(out.join("Spin Game.exe").is_file()),
            Platform::Linux => assert!(out.join("Spin Game").is_file()),
            Platform::Web => {
                assert!(out.join("umbara_player_bg.wasm").is_file());
                assert!(out.join("umbara_player.js").is_file());
                assert!(out.join("game.upak").is_file());
                let page = std::fs::read_to_string(out.join("index.html")).unwrap_or_default();
                assert_eq!(page, "<title>Spin Game</title>");
            }
            Platform::MacOs => {
                let app = out.join("Spin Game.app/Contents");
                assert!(app.join("MacOS/Spin Game").is_file());
                assert!(app.join("Resources/game.upak").is_file());
                let plist = std::fs::read_to_string(app.join("Info.plist")).unwrap_or_default();
                assert!(plist.contains("<string>Spin Game</string>"));
                assert!(
                    plist.contains("<key>CFBundleVersion</key>")
                        && plist.contains("<string>1.0.0</string>")
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn templates_are_found_beside_the_editor() {
    let dir = temp("templates");
    let host = Platform::host().unwrap_or_default();
    assert!(export::find_template(host, &dir).is_none());
    let _ = std::fs::write(dir.join(host.player_file()), b"x");
    assert!(export::find_template(host, &dir).is_some());
    let other = Platform::ALL
        .into_iter()
        .find(|&p| p != host)
        .unwrap_or_default();
    let folder = dir.join("templates").join(other.folder());
    let _ = std::fs::create_dir_all(&folder);
    let _ = std::fs::write(folder.join(other.player_file()), b"x");
    assert!(export::find_template(other, &dir).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// An editor built for debugging (in target/debug) builds games with the release player
/// beside it (target/release) when that's at least as new as its own (games run at their
/// speed); an older one is left alone (it may not read what the editor writes).
#[test]
fn debug_editors_build_with_a_fresh_release_player() {
    let dir = temp("release-template");
    let (debug, release) = (dir.join("debug"), dir.join("release"));
    let _ = std::fs::create_dir_all(&debug);
    let _ = std::fs::create_dir_all(&release);
    let host = Platform::host().unwrap_or_default();
    let file = host.player_file();
    let write = |at: &std::path::Path, ago: u64| {
        let _ = std::fs::write(at.join(file), b"x");
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(ago);
        let _ = std::fs::File::options()
            .write(true)
            .open(at.join(file))
            .and_then(|f| f.set_modified(when));
    };
    write(&debug, 60);
    write(&release, 0);
    // The folder a template was found in.
    let folder = |p: Option<std::path::PathBuf>| {
        p.and_then(|p| {
            p.parent()
                .and_then(|d| d.file_name())
                .map(|n| n.to_string_lossy().into_owned())
        })
    };
    assert_eq!(
        folder(export::find_template(host, &debug)).as_deref(),
        Some("release")
    );
    // An older release player: its own.
    write(&release, 3600);
    assert_eq!(
        folder(export::find_template(host, &debug)).as_deref(),
        Some("debug")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A project's `Web/` folder goes into its web builds: its own page (with the game's title) in
/// place of the player's, and what else it holds, folders too. Other platforms leave it out.
#[test]
fn web_builds_carry_the_projects_own_page() {
    let dir = temp("web-page");
    let (db, main) = project(&dir, SPINNER);
    let web = dir.join("web_template");
    let _ = std::fs::create_dir_all(&web);
    let player = web.join(Platform::Web.player_file());
    let _ = std::fs::write(&player, b" asm");
    for file in export::WEB_FILES {
        let _ = std::fs::write(web.join(file), "player's");
    }
    let own = dir.join(export::WEB_FOLDER);
    let _ = std::fs::create_dir_all(own.join("js"));
    let _ = std::fs::write(
        own.join("index.html"),
        "<h1>{{NAME}}</h1><script src=\"js/shop.js\"></script>",
    );
    let _ = std::fs::write(own.join("js/shop.js"), "umbara.on(\"buy\", () => {});");
    let out = dir.join("out");
    let built = export::export(&db, manifest(&main), Platform::Web, &player, &out);
    assert!(built.is_ok(), "{:?}", built.err());
    let read = |f: &str| std::fs::read_to_string(out.join(f)).unwrap_or_default();
    assert_eq!(
        read("index.html"),
        "<h1>Spin Game</h1><script src=\"js/shop.js\"></script>"
    );
    assert_eq!(read("js/shop.js"), "umbara.on(\"buy\", () => {});");
    assert_eq!(read("umbara.js"), "player's");
    let template = dir.join("fake_player");
    let _ = std::fs::write(&template, b"player");
    let desktop = dir.join("desktop");
    let built = export::export(&db, manifest(&main), Platform::Windows, &template, &desktop);
    assert!(built.is_ok(), "{:?}", built.err());
    assert!(!desktop.join("index.html").exists() && !desktop.join("js").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn web_builds_need_the_whole_web_player_and_run_here() {
    let dir = temp("web-template");
    let (db, main) = project(&dir, SPINNER);
    let lone = dir.join(Platform::Web.player_file());
    let _ = std::fs::write(&lone, b"\0asm");
    let built = export::export(&db, manifest(&main), Platform::Web, &lone, &dir.join("out"));
    let Err(e) = built else {
        unreachable!("a web player without its scripts")
    };
    assert!(e.contains("build-web.ps1"), "{e}");
    // Found during development where the build script leaves it.
    let editor = dir.join("target/debug");
    let player = dir.join("target/templates/web");
    let _ = std::fs::create_dir_all(&editor);
    let _ = std::fs::create_dir_all(&player);
    assert!(export::find_template(Platform::Web, &editor).is_none());
    let _ = std::fs::write(player.join(Platform::Web.player_file()), b"\0asm");
    assert!(
        export::find_template(Platform::Web, &editor).is_some(),
        "the build script's player"
    );
    // Beside an installed editor (they come together).
    let installed = dir.join("Umbara");
    let _ = std::fs::create_dir_all(installed.join("templates/web"));
    let _ = std::fs::write(
        installed
            .join("templates/web")
            .join(Platform::Web.player_file()),
        b"\0asm",
    );
    assert!(
        export::find_template(Platform::Web, &installed).is_some(),
        "the installed editor's player"
    );
    // Played in the browser, wherever the editor is.
    assert!(Platform::Web.runs_here());
    assert_eq!(Platform::named("WEB"), Some(Platform::Web));
    assert_eq!(Platform::named("macos"), Some(Platform::MacOs));
    assert_eq!(Platform::named("amiga"), None);
    assert_eq!(
        export::web_page("<title>{{NAME}}</title>", "Tom & \"Jerry\" <3"),
        "<title>Tom &amp; &quot;Jerry&quot; &lt;3</title>"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn game_names_become_file_names() {
    assert_eq!(export::file_name("My: Game?"), "My_ Game_");
    assert_eq!(export::file_name("  "), "Game");
    assert_eq!(export::file_name("Space Rocks"), "Space Rocks");
}

#[test]
fn built_games_instantiate_prefabs_and_switch_scenes() {
    let dir = temp("prefabs");
    let assets = dir.join("Assets");
    // A prefab: a bullet.
    let mut p = Scene::new("p");
    let bullet = p.spawn("Bullet", None);
    p.insert(bullet, MeshRenderer::default());
    let (data, _) = umbara_scene::prefab::make(&p, bullet);
    let _ = std::fs::write(
        assets.join("Bullet.uprefab"),
        umbara_scene::data_to_ron(&data).unwrap_or_default(),
    );
    let _ = std::fs::write(
        assets.join("Scripts/Gun.luau"),
        r#"local Gun = {}
Gun.bullet = Prefab()
function Gun:update(dt)
    if Time.frame == 1 then
        Scene.instantiate(self.bullet, vector.create(0, 1, 0))
    elseif Time.frame == 3 then
        Scene.load("Level2")
    end
end
return Gun
"#,
    );
    let mut level2 = Scene::new("Level2");
    level2.spawn("Finish", None);
    let _ = std::fs::write(
        assets.join("Scenes/Level2.uscene"),
        level2.to_ron().unwrap_or_default(),
    );
    let (db, _) = AssetDb::open(&assets);
    let guid = |p: &str| db.guid(&assets.join(p)).unwrap_or_default().to_owned();
    let mut main = Scene::default_3d("Main");
    let gun = main.spawn("Gun", None);
    let mut slot = ScriptSlot::new(ScriptRef::new(guid("Scripts/Gun.luau")));
    slot.set_field(
        "bullet",
        umbara_scene::components::ScriptValue::Asset(guid("Bullet.uprefab")),
    );
    main.insert(gun, Scripts { slots: vec![slot] });
    let _ = std::fs::write(
        assets.join("Scenes/Main.uscene"),
        main.to_ron().unwrap_or_default(),
    );
    let (db, _) = AssetDb::open(&assets);
    let main_guid = db
        .guid(&assets.join("Scenes/Main.uscene"))
        .unwrap_or_default()
        .to_owned();
    let pak = export::make_pak(&db, manifest(&main_guid)).map(|w| Pak::from_bytes(w.to_bytes()));
    let Ok(Ok(pak)) = pak else {
        unreachable!("the game builds");
    };
    let Ok(mut game) = Game::new(pak) else {
        unreachable!("the game starts");
    };
    game.update(1.0 / 60.0, &Input::default());
    game.update(1.0 / 60.0, &Input::default());
    assert!(
        game.scene.find("Bullet").is_some(),
        "instantiated from the pak"
    );
    game.update(1.0 / 60.0, &Input::default());
    let logs = game.take_logs();
    assert_eq!(game.scene.name, "Level2", "{logs:?}");
    assert!(game.scene.find("Finish").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_projects_input_actions_travel_with_the_game() {
    let dir = temp("input");
    let assets = dir.join("Assets");
    let _ = std::fs::write(
        assets.join("Scripts/Reader.luau"),
        "local R = {}\nfunction R:update(dt) print(Input.held(\"Dash\"), Layers.index(\"Enemies\")) end\nreturn R\n",
    );
    let (db, _) = AssetDb::open(&assets);
    let script = db
        .guid(&assets.join("Scripts/Reader.luau"))
        .unwrap_or_default()
        .to_owned();
    let mut main = Scene::new("Main");
    let e = main.spawn("Reader", None);
    main.insert(
        e,
        Scripts {
            slots: vec![ScriptSlot::new(ScriptRef::new(script))],
        },
    );
    let _ = std::fs::write(
        assets.join("Scenes/Main.uscene"),
        main.to_ron().unwrap_or_default(),
    );
    let (db, _) = AssetDb::open(&assets);
    let main_guid = db
        .guid(&assets.join("Scenes/Main.uscene"))
        .unwrap_or_default()
        .to_owned();
    let mut actions = umbara_script::InputActions::default();
    actions.maps[0].actions.push(umbara_script::InputAction {
        name: "Dash".into(),
        kind: umbara_script::ActionKind::Button,
        interaction: umbara_script::Interaction::Press,
        bindings: vec![umbara_script::Binding::control("<Keyboard>/x")],
    });
    let mut m = manifest(&main_guid);
    m.input = actions.to_ron().unwrap_or_default();
    // The layer names travel too.
    let mut layers = umbara_scene::tags::TagsAndLayers::default().layers;
    layers[12] = "Enemies".into();
    m.layers = layers;
    let pak = export::make_pak(&db, m).map(|w| Pak::from_bytes(w.to_bytes()));
    let Ok(Ok(pak)) = pak else {
        unreachable!("the game builds");
    };
    let Ok(mut game) = Game::new(pak) else {
        unreachable!("the game starts");
    };
    let mut input = Input::default();
    input.down.insert("x".into());
    game.update(0.1, &input);
    let logs: Vec<String> = game.take_logs().into_iter().map(|l| l.text).collect();
    assert_eq!(logs, ["true  12"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gamepads_poll_without_failing() {
    let mut pads = umbara_runtime::Gamepads::new();
    let mut input = Input::default();
    pads.poll(&mut input);
    pads.poll(&mut input);
    // Whatever is plugged in: connected pads report their sticks.
    assert!(
        input
            .gamepads
            .iter()
            .all(|p| p.connected && p.axes.contains_key("left_x"))
    );
}

#[test]
fn rebound_controls_are_kept_between_sessions() {
    let dir = temp("bindings");
    let mut b = std::collections::BTreeMap::new();
    b.insert("Gameplay/Jump#0".to_owned(), "<Keyboard>/j".to_owned());
    assert!(umbara_runtime::game::save_bindings(&dir, &b).is_ok());
    assert_eq!(umbara_runtime::game::load_bindings(&dir), b);
    assert!(
        umbara_runtime::game::settings_dir("My: Game").is_some_and(|d| d.ends_with("My_ Game"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn versions_read_as_three_numbers() {
    assert_eq!(export::version_text(""), "1.0.0");
    assert_eq!(export::version_text("2.4"), "2.4.0");
    assert_eq!(export::version_text("0.3.1-beta"), "0.3.1");
    assert_eq!(export::version_parts("1.2.3.4"), [1, 2, 3, 4]);
    assert_eq!(export::version_parts("x.5"), [0, 5, 0, 0]);
}

/// A Windows game's file says it's the game: its icon and its version (checked on this very
/// test program, a Windows executable).
#[cfg(windows)]
#[test]
fn windows_games_carry_their_icon_and_version() {
    let dir = temp("stamp");
    let Ok(me) = std::env::current_exe() else {
        unreachable!()
    };
    let exe = dir.join("My Game.exe");
    assert!(std::fs::copy(&me, &exe).is_ok());
    let icon = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        64,
        64,
        image::Rgba([200, 40, 160, 255]),
    ));
    let info = export::ExeInfo {
        name: "My Game".into(),
        version: "2.3.1".into(),
        company: "Some Studio".into(),
        file: "My Game.exe".into(),
    };
    let stamped = export::stamp_windows_exe(&exe, &info, Some(&icon));
    assert!(stamped.is_ok(), "{stamped:?}");
    let Ok(image) = editpe::Image::parse_file(&exe) else {
        unreachable!("still a valid executable")
    };
    let Some(res) = image.resource_directory() else {
        unreachable!("it has resources")
    };
    assert!(res.get_main_icon().is_ok_and(|i| i.is_some()));
    let Ok(Some(vi)) = res.get_version_info() else {
        unreachable!("it has version info")
    };
    let strings = &vi.strings[0].strings;
    assert_eq!(
        strings.get("ProductName").map(String::as_str),
        Some("My Game")
    );
    assert_eq!(
        strings.get("FileVersion").map(String::as_str),
        Some("2.3.1")
    );
    assert_eq!(
        strings.get("CompanyName").map(String::as_str),
        Some("Some Studio")
    );
    let v = vi.info.file_version;
    assert_eq!((v.major, v.minor), ((2 << 16) | 3, 1 << 16));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_pak_carries_only_what_the_game_uses_and_textures_compressed() {
    let dir = temp("used");
    let assets = dir.join("Assets");
    // An 8×8 texture compresses; the 2×2 one the scene uses can't, and stays a PNG. One more
    // texture and one more script nothing uses.
    let big = umbara_assets::ImageData {
        width: 8,
        height: 8,
        rgba: [10, 200, 30, 255].repeat(64),
        bc: None,
        hdr: Vec::new(),
    };
    let _ = std::fs::write(
        assets.join("Icon.png"),
        umbara_assets::pak::encode_png(&big).unwrap_or_default(),
    );
    let _ = std::fs::write(assets.join("Unused.png"), png());
    let _ = std::fs::write(assets.join("Scripts/Unused.luau"), "return {}\n");
    let (db, main) = project(&dir, SPINNER);
    let guid = |p: &str| db.guid(&assets.join(p)).unwrap_or_default().to_owned();
    let mut m = manifest(&main);
    m.icon = guid("Icon.png");
    let used = export::used_assets(&db, std::slice::from_ref(&m.icon));
    assert!(used.contains(&guid("Textures.png")) && used.contains(&guid("Scripts/Spinner.luau")));
    assert!(!used.contains(&guid("Unused.png")) && !used.contains(&guid("Scripts/Unused.luau")));
    // A script the game's scripts add by name goes in too.
    let _ = std::fs::write(assets.join("Scripts/Wobble.luau"), "return {}\n");
    let _ = std::fs::write(
        assets.join("Scripts/Spinner.luau"),
        SPINNER.replace(
            "print(",
            "self.entity:add_component(\"Wobble\")\n    print(",
        ),
    );
    let (db2, _) = AssetDb::open(&assets);
    let used2 = export::used_assets(&db2, &[]);
    let wobble = db2
        .guid(&assets.join("Scripts/Wobble.luau"))
        .unwrap_or_default();
    assert!(used2.contains(wobble) && !used2.contains(&guid("Scripts/Unused.luau")));
    let pak = export::make_pak(&db, m).map(|w| Pak::from_bytes(w.to_bytes()));
    let Ok(Ok(pak)) = pak else {
        unreachable!("the game builds");
    };
    let names: Vec<&str> = pak.names().collect();
    assert!(
        names.contains(&format!("texture/{}", guid("Icon.png")).as_str()),
        "{names:?}"
    );
    assert!(names.contains(&format!("image/{}", guid("Textures.png")).as_str()));
    assert!(!names.iter().any(|n| n.ends_with(&guid("Unused.png"))));
    // The compressed icon reads back as pixels where they're needed (the window's icon).
    let icon = umbara_assets::AssetSource::load_image(&pak, &guid("Icon.png"));
    assert!(icon.is_ok_and(|i| i.bc.is_some() && i.decoded().rgba[1] > 190));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Audio clips scenes use, and the physics settings' default material, go into the game.
#[test]
fn clips_and_the_default_physics_material_travel_with_the_game() {
    use umbara_scene::components::{
        AudioClipRef, AudioSource, PhysicsMaterial, PhysicsMaterialRef,
    };
    let dir = temp("audio");
    let assets = dir.join("Assets");
    // A tenth of a second of silence: a WAV file, 8 kHz, 16-bit mono.
    let mut wav = Vec::new();
    let n: u32 = 800;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + n * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 1] {
        wav.extend_from_slice(&v.to_le_bytes());
    }
    for v in [8000u32, 16000] {
        wav.extend_from_slice(&v.to_le_bytes());
    }
    for v in [2u16, 16] {
        wav.extend_from_slice(&v.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(n * 2).to_le_bytes());
    wav.resize(wav.len() + n as usize * 2, 0);
    let _ = std::fs::create_dir_all(&assets);
    let _ = std::fs::write(assets.join("Beep.wav"), &wav);
    let _ = std::fs::write(assets.join("Unused.ogg"), b"never read");
    let ice = umbara_assets::write_new_asset(
        &assets.join("Ice.uphysmat"),
        PhysicsMaterial {
            friction: 0.02,
            ..Default::default()
        }
        .to_ron(),
    );
    let Ok(ice) = ice else {
        unreachable!("written");
    };
    let (db, main) = project(&dir, SPINNER);
    let guid = |p: &str| db.guid(&assets.join(p)).unwrap_or_default().to_owned();
    let beep = guid("Beep.wav");
    // The cube plays the clip.
    let path = assets.join("Scenes/Main.uscene");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let Ok(mut scene) = Scene::from_ron("Main", &text) else {
        unreachable!("the scene reads");
    };
    let Some(cube) = scene.find("Cube") else {
        unreachable!()
    };
    scene.insert(
        cube,
        AudioSource {
            clip: AudioClipRef::new(beep.clone()),
            ..Default::default()
        },
    );
    let _ = std::fs::write(&path, scene.to_ron().unwrap_or_default());
    let (db, _) = AssetDb::open(&assets);
    let mut m = manifest(&main);
    m.physics = umbara_scene::settings::PhysicsSettings {
        default_material: PhysicsMaterialRef::new(ice.clone()),
        ..Default::default()
    }
    .to_toml();
    let pak = export::make_pak(&db, m).map(|w| Pak::from_bytes(w.to_bytes()));
    let Ok(Ok(pak)) = pak else {
        unreachable!("the game builds");
    };
    let names: Vec<&str> = pak.names().collect();
    assert!(
        names.contains(&format!("audio/{beep}").as_str()),
        "{names:?}"
    );
    assert!(names.contains(&format!("text/{ice}").as_str()), "{names:?}");
    assert!(!names.iter().any(|n| n.ends_with(&guid("Unused.ogg"))));
    let clip = umbara_assets::AssetSource::load_audio(&pak, &beep);
    assert_eq!(clip.ok(), Some(wav));
    // The game runs a frame with its sound (silent without a sound device).
    let Ok(mut game) = Game::new(pak) else {
        unreachable!("the game opens");
    };
    game.update(1.0 / 60.0, &umbara_script::Input::default());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A built game's interface: a button whose script counts clicks, clicked with the pointer
/// (in points, on a window at twice the scale), and drawn over the frame.
#[test]
fn buttons_in_a_built_game_run_their_scripts() {
    use umbara_scene::components::{Canvas, UiButton, UiImage, UiRect};
    let dir = temp("ui");
    let script = "local Counter = GameScript()
Counter.clicks = 0
function Counter:on_click()
    self.clicks += 1
    Log.info(`clicked {self.clicks}`)
    Screen.cursor_locked = true
end
return Counter
";
    let (_, main) = project(&dir, script);
    // The cube (with the script) becomes a button on a canvas; clicked, it locks the mouse.
    let path = dir.join("Assets/Scenes/Main.uscene");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let Ok(mut scene) = Scene::from_ron("Main", &text) else {
        unreachable!("the scene reads");
    };
    let (Some(cube), canvas) = (scene.find("Cube"), scene.spawn("Canvas", None)) else {
        unreachable!()
    };
    scene.insert(canvas, Canvas::default());
    scene.set_parent(cube, Some(canvas), None);
    scene.insert(cube, UiRect::default());
    scene.insert(cube, UiImage::default());
    scene.insert(cube, UiButton::default());
    let _ = std::fs::write(&path, scene.to_ron().unwrap_or_default());
    let (db, _) = AssetDb::open(&dir.join("Assets"));
    let pak = export::make_pak(&db, manifest(&main)).map(|w| Pak::from_bytes(w.to_bytes()));
    let Ok(Ok(pak)) = pak else {
        unreachable!("the game builds");
    };
    let Ok(mut game) = Game::new(pak) else {
        unreachable!("the game opens");
    };
    // 1920 × 1080 pixels, at 2 pixels a point: the button's centre is at (480, 270) points.
    let items = game.ui_items([1920, 1080]);
    let drawn = items
        .iter()
        .filter(|i| i.kind != umbara_runtime::ui::UiKind::Hit)
        .count();
    assert_eq!(drawn, 1, "its image");
    game.set_pixels_per_point(2.0);
    let mut input = Input {
        mouse: [480.0, 270.0],
        ..Default::default()
    };
    game.update(1.0 / 60.0, &input);
    assert!(game.ui.hovered.is_some());
    input.buttons[0] = true;
    game.update(1.0 / 60.0, &input);
    input.buttons[0] = false;
    game.update(1.0 / 60.0, &input);
    game.update(1.0 / 60.0, &input);
    // Off the button: no click.
    input.mouse = [20.0, 20.0];
    input.buttons[0] = true;
    game.update(1.0 / 60.0, &input);
    input.buttons[0] = false;
    game.update(1.0 / 60.0, &input);
    // The mouse locked (held in the middle, over the button, for the camera): the interface
    // has no pointer, and the game keeps its clicks.
    assert!(game.cursor().locked);
    input.mouse = [480.0, 270.0];
    game.update(1.0 / 60.0, &input);
    assert_eq!(game.ui.hovered, None);
    input.buttons[0] = true;
    game.update(1.0 / 60.0, &input);
    assert!(!game.ui.over_ui, "the game takes the click");
    input.buttons[0] = false;
    game.update(1.0 / 60.0, &input);
    let logs: Vec<String> = game.take_logs().into_iter().map(|l| l.text).collect();
    let clicks: Vec<&String> = logs.iter().filter(|l| l.starts_with("clicked")).collect();
    assert_eq!(clicks, ["clicked 1"], "{logs:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A project shader the scene's materials use goes into the game, which reads it; one that
/// doesn't compile stops the build, saying where.
#[test]
fn project_shaders_travel_with_the_game_and_broken_ones_stop_the_build() {
    use umbara_scene::components::MaterialRef;
    let dir = temp("shader");
    let assets = dir.join("Assets");
    let shader = |body: &str| {
        format!(
            "shader \"Test/Glow\" {{ lighting: unlit }}\n\
             properties {{ glow: Color(hdr) = (2, 1, 0, 1), }}\n\
             fn surface(in: SurfaceInput) -> Surface {{\n    var s = default_surface();\n    {body}\n    return s;\n}}\n"
        )
    };
    let _ = std::fs::create_dir_all(assets.join("Shaders"));
    let _ = std::fs::write(
        assets.join("Shaders/Glow.ushader"),
        shader("s.emission = props.glow.rgb;"),
    );
    let (db, main) = project(&dir, SPINNER);
    let guid = |db: &AssetDb, p: &str| db.guid(&assets.join(p)).unwrap_or_default().to_owned();
    let shader_guid = guid(&db, "Shaders/Glow.ushader");
    let _ = std::fs::write(
        assets.join("Glow.umat"),
        format!("(shader: \"{shader_guid}\")"),
    );
    let (db, _) = AssetDb::open(&assets);
    let material = guid(&db, "Glow.umat");
    // The cube uses the material.
    let scene_path = assets.join("Scenes/Main.uscene");
    let text = std::fs::read_to_string(&scene_path).unwrap_or_default();
    let Ok(mut scene) = Scene::from_ron("Main", &text) else {
        unreachable!("the scene reads");
    };
    let Some(cube) = scene.find("Cube") else {
        unreachable!("a cube");
    };
    let Some(mut mr) = scene.get::<MeshRenderer>(cube) else {
        unreachable!("with a renderer");
    };
    mr.material = MaterialRef::new(&material);
    scene.insert(cube, mr);
    let _ = std::fs::write(&scene_path, scene.to_ron().unwrap_or_default());
    let (db, _) = AssetDb::open(&assets);
    let pak = export::make_pak(&db, manifest(&main)).map(|w| Pak::from_bytes(w.to_bytes()));
    let Ok(Ok(pak)) = pak else {
        unreachable!("the game builds");
    };
    assert!(pak.names().any(|n| n == format!("text/{shader_guid}")));
    let mut cache = umbara_assets::AssetCache::default();
    let read = cache.shader(&pak, &shader_guid);
    assert!(
        read.is_ok_and(|d| d.name == "Test/Glow"),
        "the game reads it"
    );
    // Broken on line 5: the build stops there.
    let _ = std::fs::write(
        assets.join("Shaders/Glow.ushader"),
        shader("s.emission = props.glow;"),
    );
    let e = export::make_pak(&db, manifest(&main))
        .err()
        .unwrap_or_default();
    assert!(e.contains("Shaders/Glow.ushader: line 5"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Data files a script names by path go into the build (those nothing names don't), and the
/// built game reads them.
#[test]
fn built_games_carry_the_data_files_their_scripts_read() {
    let dir = temp("data");
    let _ = std::fs::create_dir_all(dir.join("Assets/Levels"));
    let _ = std::fs::write(
        dir.join("Assets/Levels/one.json"),
        r#"{"name": "Caves", "waves": [3, 5]}"#,
    );
    let _ = std::fs::write(dir.join("Assets/unused.csv"), "a,b\n1,2\n");
    let (db, main) = project(
        &dir,
        r#"--!strict
local Reader = {}
function Reader:start()
    local level = Data.json("Levels/one.json")
    print(level.name .. " " .. level.waves[2])
end
return Reader
"#,
    );
    let guid = |p: &str| {
        db.guid(&dir.join("Assets").join(p))
            .unwrap_or_default()
            .to_owned()
    };
    let pak = export::make_pak(&db, manifest(&main));
    let Ok(pak) = pak else {
        unreachable!("{:?}", pak.err());
    };
    let Ok(pak) = Pak::from_bytes(pak.to_bytes()) else {
        unreachable!("reads back");
    };
    assert!(
        pak.get(&format!("data/{}", guid("Levels/one.json")))
            .is_some()
    );
    assert!(pak.get(&format!("data/{}", guid("unused.csv"))).is_none());
    let Ok(mut game) = Game::new(pak) else {
        unreachable!("the game opens");
    };
    game.update(1.0 / 60.0, &Input::default());
    let logs: Vec<String> = game.take_logs().into_iter().map(|l| l.text).collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(logs.iter().any(|l| l == "Caves 5"), "{logs:?}");
}

/// A texture only an animation clip names (a sprite flipbook's frame) goes into the build.
#[test]
fn builds_carry_the_textures_clips_key() {
    use umbara_scene::animation::{AnimationClip, AnimationTrack, KeyValue, Keyframe};
    use umbara_scene::components::{Animation, AnimationClipRef};
    let dir = temp("cliptex");
    let (db, _) = project(&dir, SPINNER);
    let assets = dir.join("Assets");
    let _ = std::fs::write(assets.join("Frame2.png"), png());
    let (db2, _) = AssetDb::open(&assets);
    drop(db);
    let frame = db2
        .guid(&assets.join("Frame2.png"))
        .unwrap_or_default()
        .to_owned();
    let clip = AnimationClip {
        rest: Vec::new(),
        events: Vec::new(),
        tracks: vec![AnimationTrack {
            path: String::new(),
            property: "Mesh Renderer.texture".into(),
            keys: vec![Keyframe {
                time: 0.5,
                value: KeyValue::Text(frame.clone()),
                interpolation: Default::default(),
            }],
        }],
    };
    let _ = std::fs::write(assets.join("Flip.uanim"), clip.to_ron());
    let (db3, _) = AssetDb::open(&assets);
    let clip_guid = db3
        .guid(&assets.join("Flip.uanim"))
        .unwrap_or_default()
        .to_owned();
    let scene_path = assets.join("Scenes/Main.uscene");
    let text = std::fs::read_to_string(&scene_path).unwrap_or_default();
    let Ok(mut scene) = Scene::from_ron("Main", &text) else {
        unreachable!("the scene reads");
    };
    let Some(cube) = scene.find("Cube") else {
        unreachable!()
    };
    scene.insert(
        cube,
        Animation {
            clip: AnimationClipRef::new(clip_guid),
            ..Default::default()
        },
    );
    let _ = std::fs::write(&scene_path, scene.to_ron().unwrap_or_default());
    let (db, _) = AssetDb::open(&assets);
    let main = db.guid(&scene_path).unwrap_or_default().to_owned();
    let used = export::used_assets(&db, &[main]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(used.contains(&frame), "the clip's texture is used");
}

/// A build keeps what it compressed (in the import cache's cooked results): the next build
/// reads it back rather than compressing again. A cancelled build stops.
#[test]
fn builds_reuse_what_they_cooked_and_can_be_cancelled() {
    let dir = temp("cooked");
    let (mut db, main) = project(&dir, SPINNER);
    db.set_import_cache(Some(dir.join("Library/Imported")));
    let texture = db
        .guid(&dir.join("Assets/Textures.png"))
        .unwrap_or_default()
        .to_owned();
    let first = export::make_pak(&db, manifest(&main));
    let Ok(first) = first else {
        unreachable!("{:?}", first.err());
    };
    let cooked = dir.join(format!("Library/Imported/{texture}.cooked"));
    assert!(cooked.is_file(), "kept");
    let second = export::make_pak(&db, manifest(&main));
    assert!(second.is_ok_and(|p| p.get(&format!("texture/{texture}"))
        == first.get(&format!("texture/{texture}"))
        || p.get(&format!("image/{texture}")) == first.get(&format!("image/{texture}"))));
    let progress = export::Progress::default();
    progress
        .cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let cancelled = export::make_pak_with(&db, manifest(&main), &progress);
    assert!(cancelled.is_err_and(|e| e.contains("cancelled")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// With Scenes In Build listed, only those scenes (and the main one) go in the pak, and what
/// only the others use stays out; with none listed, every scene does.
#[test]
fn builds_take_only_the_scenes_in_build() {
    let dir = temp("scene-list");
    let (db, main) = project(&dir, SPINNER);
    let assets = dir.join("Assets");
    // Another scene, as Main but with its own script.
    let _ = std::fs::write(assets.join("Scripts/Other.luau"), SPINNER);
    let (db2, _) = AssetDb::open(&assets);
    let guid = |db: &AssetDb, p: &str| db.guid(&assets.join(p)).unwrap_or_default().to_owned();
    let (spinner, other_script) = (
        guid(&db2, "Scripts/Spinner.luau"),
        guid(&db2, "Scripts/Other.luau"),
    );
    let text = std::fs::read_to_string(assets.join("Scenes/Main.uscene")).unwrap_or_default();
    let _ = std::fs::write(
        assets.join("Scenes/Other.uscene"),
        text.replace(&spinner, &other_script),
    );
    drop(db);
    let (db, _) = AssetDb::open(&assets);
    let other = guid(&db, "Scenes/Other.uscene");
    let all = export::used_assets(&db, &[]);
    assert!(
        all.contains(&other) && all.contains(&other_script),
        "none listed: every scene"
    );
    let listed = export::used_assets_of(&db, std::slice::from_ref(&main), &[]);
    assert!(listed.contains(&main) && listed.contains(&spinner));
    assert!(!listed.contains(&other), "not in the list");
    assert!(
        !listed.contains(&other_script),
        "only the other scene uses it"
    );
    // A build with the list: the main scene in it even when it isn't listed.
    let mut m = manifest(&main);
    m.scenes = vec![other.clone()];
    let pak = export::make_pak(&db, m);
    let _ = std::fs::remove_dir_all(&dir);
    let Ok(pak) = pak else {
        unreachable!("{:?}", pak.err());
    };
    assert!(
        pak.get(&format!("scene/{main}")).is_some(),
        "where it starts"
    );
    assert!(pak.get(&format!("scene/{other}")).is_some(), "listed");
}

/// A build takes the modules its scripts require (and theirs), and leaves out the scripts no
/// one uses.
#[test]
fn builds_take_the_modules_scripts_require() {
    let dir = temp("modules");
    let spinner = SPINNER.replace(
        "local Spinner = {}",
        "local Maths = require(\"./Shared/Maths\")\nlocal Spinner = {}",
    );
    let assets = dir.join("Assets");
    let _ = std::fs::create_dir_all(assets.join("Scripts/Shared"));
    let _ = std::fs::write(
        assets.join("Scripts/Shared/Maths.luau"),
        "local Clamp = require('../Clamp.luau')\nreturn { clamp = Clamp }\n",
    );
    let _ = std::fs::write(
        assets.join("Scripts/Clamp.luau"),
        "return function(x: number) return x end\n",
    );
    let _ = std::fs::write(assets.join("Scripts/Unused.luau"), "return {}\n");
    let (db, main) = project(&dir, &spinner);
    let guid = |p: &str| db.guid(&assets.join(p)).unwrap_or_default().to_owned();
    let used = export::used_assets(&db, &[main]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        used.contains(&guid("Scripts/Shared/Maths.luau")),
        "required"
    );
    assert!(
        used.contains(&guid("Scripts/Clamp.luau")),
        "required by what's required"
    );
    assert!(!used.contains(&guid("Scripts/Unused.luau")), "not required");
}

/// An SVG texture travels as it is (the interface draws it sharp at any size), and the built
/// game reads it as an image too.
#[test]
fn built_games_carry_svg_images_as_they_are() {
    use umbara_assets::AssetSource;
    let dir = temp("svg");
    let (db, _) = project(&dir, SPINNER);
    let assets = dir.join("Assets");
    let icon = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="16" height="8" fill="#0f0"/></svg>"##;
    let _ = std::fs::write(assets.join("Icon.svg"), icon);
    drop(db);
    let (db, _) = AssetDb::open(&assets);
    let svg = db
        .guid(&assets.join("Icon.svg"))
        .unwrap_or_default()
        .to_owned();
    assert_eq!(db.load_vector(&svg).ok().as_deref(), Some(icon.as_bytes()));
    let scene_path = assets.join("Scenes/Main.uscene");
    let text = std::fs::read_to_string(&scene_path).unwrap_or_default();
    let Ok(mut scene) = Scene::from_ron("Main", &text) else {
        unreachable!("the scene reads");
    };
    let Some(cube) = scene.find("Cube") else {
        unreachable!()
    };
    scene.insert(
        cube,
        MeshRenderer {
            texture: TextureRef::new(svg.clone()),
            ..MeshRenderer::default()
        },
    );
    let _ = std::fs::write(&scene_path, scene.to_ron().unwrap_or_default());
    let (db, _) = AssetDb::open(&assets);
    let main = db.guid(&scene_path).unwrap_or_default().to_owned();
    let pak = export::make_pak(&db, manifest(&main));
    let _ = std::fs::remove_dir_all(&dir);
    let Ok(pak) = pak else {
        unreachable!("{:?}", pak.err());
    };
    let Ok(pak) = Pak::from_bytes(pak.to_bytes()) else {
        unreachable!("reads back");
    };
    assert_eq!(pak.load_vector(&svg).ok().as_deref(), Some(icon.as_bytes()));
    let Ok(img) = pak.load_image(&svg) else {
        unreachable!("an image too");
    };
    assert_eq!((img.width, img.height), (1024, 512));
}

/// A WebAssembly module in a script slot goes into the game as it is, and runs there: the
/// cube turns 90 degrees a second about Y (half a second: 45).
#[test]
fn webassembly_modules_travel_with_the_game_and_run() {
    const TURN: &str = r#"(module
  (import "umbara" "get_vec3" (func $get (param i64 i32 i32) (result i32)))
  (import "umbara" "set_vec3" (func $set (param i64 i32 f32 f32 f32) (result i32)))
  (memory (export "memory") 1)
  (func (export "update") (param $dt f32)
    (drop (call $get (i64.const 0) (i32.const 1) (i32.const 16)))
    (drop (call $set (i64.const 0) (i32.const 1)
      (f32.load (i32.const 16))
      (f32.add (f32.load (i32.const 20)) (f32.mul (local.get $dt) (f32.const 90)))
      (f32.load (i32.const 24))))))"#;
    let dir = temp("wasm");
    let assets = dir.join("Assets");
    let Ok(code) = wat::parse_str(TURN) else {
        unreachable!("the module is WAT");
    };
    let _ = std::fs::write(assets.join("Scripts/Turn.wasm"), &code);
    let (db, _) = AssetDb::open(&assets);
    let module = db
        .guid(&assets.join("Scripts/Turn.wasm"))
        .unwrap_or_default()
        .to_owned();
    assert_eq!(
        db.get(&module).map(|a| a.kind),
        Some(umbara_assets::AssetKind::WasmModule)
    );
    let mut scene = Scene::default_3d("Main");
    let Some(cube) = scene.find("Cube") else {
        unreachable!("the default scene has a cube");
    };
    scene.insert(
        cube,
        Scripts {
            slots: vec![ScriptSlot::new(ScriptRef::new(&module))],
        },
    );
    let _ = std::fs::write(
        assets.join("Scenes/Main.uscene"),
        scene.to_ron().unwrap_or_default(),
    );
    let (db, _) = AssetDb::open(&assets);
    let main = db
        .guid(&assets.join("Scenes/Main.uscene"))
        .unwrap_or_default()
        .to_owned();
    let pak = export::make_pak(&db, manifest(&main)).map(|w| Pak::from_bytes(w.to_bytes()));
    let Ok(Ok(pak)) = pak else {
        unreachable!("the game builds");
    };
    let game = Game::new(pak);
    let Ok(mut game) = game else {
        unreachable!("{:?}", game.err());
    };
    assert_eq!(game.script_count(), 1);
    for _ in 0..30 {
        game.update(1.0 / 60.0, &Input::default());
    }
    let Some(cube) = game.scene.find("Cube") else {
        unreachable!("the cube is still there");
    };
    let (yaw, _, _) = game
        .scene
        .transform(cube)
        .rotation
        .to_euler(glam::EulerRot::YXZ);
    assert!(
        (yaw.to_degrees() - 45.0).abs() < 0.5,
        "{} ({:?})",
        yaw.to_degrees(),
        game.take_logs()
    );
    // A module importing what the engine doesn't have stops the build, saying which.
    let Ok(bad) = wat::parse_str(r#"(module (import "umbara" "fly" (func)))"#) else {
        unreachable!();
    };
    let _ = std::fs::write(assets.join("Scripts/Turn.wasm"), &bad);
    let e = export::make_pak(&db, manifest(&main))
        .err()
        .unwrap_or_default();
    assert!(e.contains("Turn.wasm") && e.contains("umbara.fly"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a drawn texture looks like, to compare the editor's with a built game's: its size, its
/// import settings, and its average colour per channel (0 to 255) as its pixels decode.
type Looks = ([u32; 2], umbara_assets::TextureImport, [f32; 4]);

fn looks(t: &umbara_render::Texture) -> Looks {
    let img = t.image.decoded();
    let px = img.rgba.as_chunks::<4>().0;
    let mut sum = [0.0f32; 4];
    for p in px {
        for c in 0..4 {
            sum[c] += f32::from(p[c]);
        }
    }
    let n = px.len().max(1) as f32;
    ([img.width, img.height], t.import, sum.map(|s| s / n))
}

/// Every texture a drawn material uses, by what it's for (`base_map`, a project shader's
/// properties by their order), with how it looks.
fn material_textures(m: &umbara_render::Material) -> Vec<(String, Looks)> {
    let mut out = Vec::new();
    for (name, t) in [
        ("base_map", &m.base_map),
        ("mask_map", &m.mask_map),
        ("normal_map", &m.normal_map),
        ("emission_map", &m.emission_map),
    ] {
        if let Some(t) = t {
            out.push((name.to_owned(), looks(t)));
        }
    }
    if let Some(c) = &m.custom {
        for (i, t) in c.textures.iter().enumerate() {
            if let Some(t) = t {
                out.push((format!("{}#{i}", c.shader.name), looks(t)));
            }
        }
    }
    out
}

/// A built game draws its scene as the editor does: the same items, each material with the
/// same textures, of the same size, settings and colours (within what block compression
/// changes), whatever their files are (TGA has no signature: it once went in as its file and
/// the game, sniffing it, drew white), normal maps, textures without mips or made smaller, a
/// project shader's textures, and a terrain's layers.
#[test]
fn a_built_game_draws_its_scene_as_the_editor_does() {
    use umbara_assets::material::{TextureImport, TextureKind};
    use umbara_scene::components::{MaterialRef, Terrain, TerrainDataRef};
    let dir = temp("parity");
    let assets = dir.join("Assets");
    let _ = std::fs::create_dir_all(assets.join("Textures"));
    // Pictures in the formats projects bring: a gradient with alpha, so each is told apart.
    let picture = |w: u32, h: u32, tint: [u8; 3]| {
        image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([
                (tint[0] as u32 * x / w.max(1)) as u8,
                (tint[1] as u32 * y / h.max(1)) as u8,
                tint[2],
                255 - (64 * x / w.max(1)) as u8,
            ])
        })
    };
    let save = |name: &str, img: image::RgbaImage, format: image::ImageFormat| {
        let path = assets.join("Textures").join(name);
        let ok = if format == image::ImageFormat::Jpeg || format == image::ImageFormat::Bmp {
            image::DynamicImage::ImageRgba8(img)
                .to_rgb8()
                .save_with_format(&path, format)
        } else {
            img.save_with_format(&path, format)
        };
        assert!(ok.is_ok(), "{name}: {ok:?}");
    };
    save(
        "Bark.tga",
        picture(64, 64, [200, 120, 40]),
        image::ImageFormat::Tga,
    );
    save(
        "Photo.jpg",
        picture(64, 32, [90, 200, 60]),
        image::ImageFormat::Jpeg,
    );
    save(
        "Bump.png",
        picture(64, 64, [128, 128, 255]),
        image::ImageFormat::Png,
    );
    save(
        "Pixels.png",
        picture(16, 16, [250, 30, 30]),
        image::ImageFormat::Png,
    );
    save(
        "Large.png",
        picture(256, 256, [30, 30, 250]),
        image::ImageFormat::Png,
    );
    save(
        "Grass.bmp",
        picture(32, 32, [60, 180, 70]),
        image::ImageFormat::Bmp,
    );
    let _ = std::fs::create_dir_all(assets.join("Shaders"));
    let _ = std::fs::write(
        assets.join("Shaders/Tinted.ushader"),
        "shader \"Test/Tinted\" { lighting: lit }\n\
         properties { albedo: Texture2D = white, }\n\
         fn surface(in: SurfaceInput) -> Surface {\n    var s = default_surface();\n    \
         s.albedo = sample(albedo, in.uv).rgb;\n    return s;\n}\n",
    );
    let (mut db, _) = AssetDb::open(&assets);
    let guid = |db: &AssetDb, p: &str| db.guid(&assets.join(p)).unwrap_or_default().to_owned();
    let tex = |db: &AssetDb, name: &str| guid(db, &format!("Textures/{name}"));
    let set = |db: &mut AssetDb, name: &str, f: &dyn Fn(&mut TextureImport)| {
        let g = tex(db, name);
        let mut s = db.get(&g).map(|a| a.texture).unwrap_or_default();
        f(&mut s);
        assert!(db.set_texture_import(&g, s).is_ok());
    };
    set(&mut db, "Bump.png", &|s| s.kind = TextureKind::NormalMap);
    set(&mut db, "Pixels.png", &|s| s.mipmaps = false);
    set(&mut db, "Large.png", &|s| s.max_size = 64);
    let shader = guid(&db, "Shaders/Tinted.ushader");
    let _ = std::fs::write(
        assets.join("Stone.umat"),
        format!(
            "(shader: \"builtin:standard\", properties: {{ \"base_map\": Texture(\"{}\"), \
             \"normal_map\": Texture(\"{}\"), \"mask_map\": Texture(\"{}\") }})",
            tex(&db, "Bark.tga"),
            tex(&db, "Bump.png"),
            tex(&db, "Large.png"),
        ),
    );
    let _ = std::fs::write(
        assets.join("Tinted.umat"),
        format!(
            "(shader: \"{shader}\", properties: {{ \"albedo\": Texture(\"{}\") }})",
            tex(&db, "Photo.jpg")
        ),
    );
    let mut ground = umbara_scene::terrain::TerrainData::new(9, glam::Vec3::new(8.0, 2.0, 8.0), 8);
    ground.layers = vec![umbara_scene::terrain::TerrainLayer {
        texture: TextureRef::new(tex(&db, "Grass.bmp")),
        ..Default::default()
    }];
    let _ = std::fs::write(assets.join("Ground.uterrain"), ground.to_bytes());
    let (db, _) = AssetDb::open(&assets);
    let mut scene = Scene::default_3d("Main");
    let Some(cube) = scene.find("Cube") else {
        unreachable!("the default scene has a cube");
    };
    let renderer = |material: &str, texture: &str| MeshRenderer {
        material: MaterialRef::new(material.to_owned()),
        texture: TextureRef::new(texture.to_owned()),
        ..MeshRenderer::default()
    };
    scene.insert(cube, renderer(&guid(&db, "Stone.umat"), ""));
    for (name, x, mr) in [
        ("Tinted", 2.0, renderer(&guid(&db, "Tinted.umat"), "")),
        ("Pixel Art", -2.0, renderer("", &tex(&db, "Pixels.png"))),
    ] {
        let e = scene.spawn(name, None);
        scene.set_transform(
            e,
            umbara_scene::components::Transform::from_position(glam::Vec3::new(x, 0.5, 0.0)),
        );
        scene.insert(e, mr);
    }
    let land = scene.spawn("Land", None);
    scene.insert(
        land,
        Terrain {
            data: TerrainDataRef::new(guid(&db, "Ground.uterrain")),
            ..Default::default()
        },
    );
    let _ = std::fs::write(
        assets.join("Scenes/Main.uscene"),
        scene.to_ron().unwrap_or_default(),
    );
    let (mut db, _) = AssetDb::open(&assets);
    db.set_import_cache(Some(dir.join("Library/Imported")));
    let main = guid(&db, "Scenes/Main.uscene");

    // The editor: the scene as saved, drawn from the project's files.
    let size = [160, 90];
    let mut cache = umbara_assets::AssetCache::default();
    let scene = Scene::from_ron(
        "Main",
        &std::fs::read_to_string(assets.join("Scenes/Main.uscene")).unwrap_or_default(),
    );
    let Ok(scene) = scene else {
        unreachable!("{:?}", scene.err());
    };
    // Twice: what's read on another thread is there the second time.
    let mut state = umbara_runtime::frame::FrameState::default();
    let draw_editor = |cache: &mut umbara_assets::AssetCache,
                       state: &mut umbara_runtime::frame::FrameState| {
        umbara_runtime::frame::cameras(
            &scene,
            &db,
            cache,
            state,
            &umbara_scene::settings::GraphicsSettings::default(),
            umbara_runtime::frame::FrameInput {
                size,
                dt: 1.0 / 60.0,
            },
            &|_| false,
        )
    };
    let _ = draw_editor(&mut cache, &mut state);
    let editor = draw_editor(&mut cache, &mut state);

    // The game: the same scene, built.
    let pak = export::make_pak(&db, manifest(&main));
    let Ok(pak) = pak else {
        unreachable!("{:?}", pak.err());
    };
    let pak = Pak::from_bytes(pak.to_bytes());
    let Ok(pak) = pak else {
        unreachable!("{:?}", pak.err());
    };
    let game = Game::new(pak);
    let Ok(mut game) = game else {
        unreachable!("{:?}", game.err());
    };
    let built = game.frame(size, 1.0 / 60.0);

    assert_eq!(editor.len(), 1);
    assert_eq!(built.len(), 1);
    let by_id = |items: &[umbara_render::DrawItem]| {
        let mut v: Vec<(u32, Vec<_>)> = items
            .iter()
            .filter(|i| i.id != 0)
            .map(|i| (i.id, material_textures(&i.material)))
            .collect();
        v.sort_by_key(|x| x.0);
        v
    };
    let (ours, theirs) = (by_id(&editor[0].items), by_id(&built[0].items));
    assert_eq!(
        ours.iter().map(|x| x.0).collect::<Vec<_>>(),
        theirs.iter().map(|x| x.0).collect::<Vec<_>>(),
        "the same things drawn"
    );
    let mut checked = 0;
    for ((id, a), (_, b)) in ours.iter().zip(&theirs) {
        let names = |v: &Vec<(String, _)>| v.iter().map(|x| x.0.clone()).collect::<Vec<_>>();
        assert_eq!(names(a), names(b), "item {id}: the same textures");
        for ((name, (size_a, import_a, colour_a)), (_, (size_b, import_b, colour_b))) in
            a.iter().zip(b)
        {
            assert_eq!(size_a, size_b, "item {id}'s {name}: its size");
            assert_eq!(import_a, import_b, "item {id}'s {name}: its settings");
            // A normal map goes as two channels (its third worked out): red and green only.
            let channels = if import_a.kind == TextureKind::NormalMap {
                2
            } else {
                4
            };
            for c in 0..channels {
                assert!(
                    (colour_a[c] - colour_b[c]).abs() < 8.0,
                    "item {id}'s {name}: channel {c} averages {} in the editor, {} built",
                    colour_a[c],
                    colour_b[c]
                );
            }
            checked += 1;
        }
    }
    // The cube's three, the project shader's one, the pixel art's, the terrain's layer.
    assert!(checked >= 6, "{checked} textures compared");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A model whose picture is a file of its own beside it: changed, the next build cooks the
/// model again (as the editor imports it again), not the one it cooked before.
#[test]
fn builds_cook_a_model_again_when_its_pictures_change() {
    let dir = temp("model-sources");
    let assets = dir.join("Assets");
    let _ = std::fs::create_dir_all(&assets);
    let gltf = umbara_assets::testing::rich_gltf();
    // Its picture as a file beside it, not inside it.
    let Some(start) = gltf.find("\"uri\": \"data:image/png") else {
        unreachable!("the test model has a picture");
    };
    let end = gltf[start..]
        .find("\"}")
        .map_or(gltf.len(), |i| start + i + 1);
    let gltf = format!("{}\"uri\": \"skin.png\"{}", &gltf[..start], &gltf[end..]);
    let _ = std::fs::write(assets.join("Thing.gltf"), gltf);
    let picture = |c: u8, n: u32| {
        let img = image::RgbaImage::from_pixel(n, n, image::Rgba([c, 0, 0, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        let _ = img.write_to(&mut out, image::ImageFormat::Png);
        out.into_inner()
    };
    let _ = std::fs::write(assets.join("skin.png"), picture(250, 8));
    let (db, _) = AssetDb::open(&assets);
    let model = db
        .guid(&assets.join("Thing.gltf"))
        .unwrap_or_default()
        .to_owned();
    let mut scene = Scene::default_3d("Main");
    let Some(cube) = scene.find("Cube") else {
        unreachable!("the default scene has a cube");
    };
    scene.insert(
        cube,
        MeshRenderer {
            mesh: umbara_scene::components::MeshRef::new(format!("{model}#m0")),
            ..MeshRenderer::default()
        },
    );
    let _ = std::fs::create_dir_all(assets.join("Scenes"));
    let _ = std::fs::write(
        assets.join("Scenes/Main.uscene"),
        scene.to_ron().unwrap_or_default(),
    );
    let built = |assets: &Path| {
        let (mut db, _) = AssetDb::open(assets);
        db.set_import_cache(Some(dir.join("Library/Imported")));
        let main = db
            .guid(&assets.join("Scenes/Main.uscene"))
            .unwrap_or_default()
            .to_owned();
        let pak = export::make_pak(&db, manifest(&main));
        let Ok(pak) = pak else {
            unreachable!("{:?}", pak.err());
        };
        pak.get(&format!("model/{model}")).map(<[u8]>::to_vec)
    };
    let first = built(&assets);
    assert!(first.is_some(), "the model is in the game");
    assert_eq!(built(&assets), first, "unchanged: cooked once");
    // The picture painted over (another size, so it reads as changed at once).
    let _ = std::fs::write(assets.join("skin.png"), picture(10, 16));
    let second = built(&assets);
    assert!(second.is_some());
    assert_ne!(second, first, "cooked again with its new picture");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A synthesizer's recorded samples travel with it: a build that takes the synthesizer
/// takes the clips its Sample nodes play.
#[test]
fn builds_take_the_clips_synthesizers_play() {
    let dir = temp("synth");
    let assets = dir.join("Assets");
    let _ = std::fs::create_dir_all(assets.join("Scripts"));
    let _ = std::fs::write(assets.join("Beep.wav"), b"not really");
    let (db, _) = project(&dir, SPINNER);
    let guid = |db: &umbara_assets::AssetDb, p: &str| {
        db.guid(&assets.join(p)).unwrap_or_default().to_owned()
    };
    let beep = guid(&db, "Beep.wav");
    let _ = std::fs::write(
        assets.join("Engine.usynth"),
        format!("(units: [Sample(clip: \"{beep}\")])"),
    );
    let (db, _) = project(&dir, SPINNER);
    let engine = guid(&db, "Engine.usynth");
    let used = export::used_assets(&db, std::slice::from_ref(&engine));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!beep.is_empty() && !engine.is_empty());
    assert!(used.contains(&beep), "the synthesizer's sample");
}
