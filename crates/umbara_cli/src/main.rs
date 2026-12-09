//! `umbara-cli`: an Umbara project from the command line, without the editor. What a build
//! server, a script or an agent needs: check the project, look into a scene, run it without
//! a window (with input played back) and capture what it shows.
//!
//! ```text
//! umbara-cli check <project> [--no-types] [--strict]
//! umbara-cli dump <project> [scene] [--no-components]
//! umbara-cli smoke <project>
//! umbara-cli run <project> [scene] [--seconds S] [--input SPEC] [--watch NAME]… [--shot PNG] [--edit FILE]…
//! umbara-cli shot <project> [scene] -o PNG [--size WxH[,WxH…]] [--edit FILE]… [--ui-only]
//! umbara-cli frames <project> [scene] -o DIR [--frames N] [--scale S] [--upscaler U] [--reference K]…
//! umbara-cli bench <project> [scene] [--frames N] [--size WxH] [--camera PATH] [--json FILE]
//! umbara-cli place|spawn|set|terrain <project> <scene> …
//! umbara-cli sync <project> [scene]
//! umbara-cli build <project> [--output DIR] [--platform P]
//! umbara-cli generate <project> <script.luau> [--arg NAME=VALUE]…
//! umbara-cli impostor <project> <model|prefab|entity> [--scene SCENE] [--resolution N] …
//! umbara-cli guid <project> <path>      umbara-cli path <project> <guid>
//! umbara-cli refs <project> <guid|path>
//! umbara-cli package export|import|list <project> …
//! umbara-cli new <folder> <name>
//! ```

mod args;
mod bench;
mod build;
mod check;
mod dump;
mod edit;
mod fgmeter;
mod flicker;
mod frames;
mod generate;
mod impostor;
mod navmesh;
mod occlusion;
mod package;
mod probes;
mod refs;
mod run;
mod session;
mod smoke;
mod visual;

const USAGE: &str = "\
umbara-cli: Umbara projects without the editor.

  check <project> [--no-types] [--strict]
      Reads every asset: scenes, prefabs, materials, clips, controllers, settings (RON that
      doesn't parse), references to assets that don't exist (or a model's mesh it doesn't
      have), scripts that don't compile (and their types, with luau-lsp), shaders that don't
      validate, models and images that can't be imported. Prints `file:line: level: what`;
      exits 1 on errors (on warnings too with --strict).

  dump <project> [scene] [--no-components]
      A scene's entities as a tree, with their components (asset references named).

  run <project> [scene] [--seconds S] [--fps N] [--input SPEC] [--watch NAME]...
                [--shot PNG] [--size WxH] [--stats] [--dump]
      Plays the scene without a window for S seconds (3 by default) at a fixed step,
      printing what scripts log. --input plays input back, `;`-separated:
        KEY@T0-T1       a key or mouse button held (w, space, shift, mouse0, mouse1…)
        KEY@T           pressed for one frame
        look=DX,DY@T0-T1  the mouse moved this much a frame
        pointer=X,Y@T   the pointer at X,Y (points) from then on
      --watch prints where an entity is (each second and at the end); --shot captures
      the game's view at the end (--stats: what it drew, its triangles, what occlusion
      culling left out, the heaviest meshes); --dump prints the scene's tree at the end. Exits 1 if
      a script failed. --edit FILE changes a copy of the scene first (see shot).

  smoke <project>
      The project's own tests, from its smoke.txt: a command of this tool a line (check,
      run, shot, dump, refs, build; the project left out), each passing when it exits 0;
      `expect TEXT` under one: a line it printed has TEXT (the expects in that order);
      `never TEXT`: none has it. Exits 1 if one fails:
        check --no-types
        run Main --seconds 4 --input \"space@1-1.2\"
        expect Ball launched
        never warning:

  shot <project> [scene] -o PNG [--size WxH[,WxH…]] [--edit FILE]… [--ui-only] [--stats]
      The scene as the game shows it at its start: its first two frames played (scripts
      started, animation posed), its cameras and interface drawn. Several sizes: a PNG
      each (out-1920x1080.png…), to see the interface's anchors at work. --edit FILE:
      batch lines (set, spawn, place, scene) applied to the scene first, in memory (its
      file stays as it is): a gauge at 7000 r/min, a panel moved, a state to look at.
      --ui-only: the interface alone, over grey (quicker; no world drawn).

  frames <project> [scene] -o DIR [--frames N] [--fps N] [--warmup S] [--size WxH]
         [--scale S] [--upscaler point|bilinear|dittosr] [--sharpness K]
         [--aa none|fxaa|smaa|taa] [--camera PATH] [--input SPEC] [--edit FILE]...
         [--reference K] [--far X,Y,W,H] [--crop X,Y,W,H] [--sheet] [--anim] [--no-png]
         [--gpu-times]
      Plays the scene as run does and records N frames (60) of its view after S seconds
      (1), at a fixed step, without the interface: what one shot can't show, temporal
      anti-aliasing and upscaling at work. Writes DIR/frame_0000.png... and measures how
      steady they are, in luma steps (0-255): the change from frame to frame (flicker),
      and what goes back and forth over three frames (shimmer); with --reference K,
      against the same frames drawn at K x K samples a pixel (natively, without
      anti-aliasing): the changes the reference doesn't have (excess), its own shimmer,
      the error, PSNR and sharpness (below 1 blurrier than it). Over the whole image, its edges, its far
      part (--far, in pixels; the upper half unless given) and the edges there. Prints
      them, and writes metrics.json and flicker.png (where it shimmers).
      --scale, --upscaler, --sharpness and --aa replace the screen camera's own;
      --camera moves it: `T:X,Y,Z>X,Y,Z;...`, where the eye is and what it looks at, at
      T seconds of the recording. --sheet: the first 8 frames and the heat map side by
      side (sheet.png); --anim: an animated PNG of them all (anim.png); --crop: of that
      part only. --gpu-times: nothing written, the GPU's time for each pass instead (two
      frames in flight, as the player).

  bench <project> [scene] [--frames N] [--warmup S] [--size WxH] [--camera PATH]
        [--input SPEC] [--edit FILE]... [--json FILE] [--serial] [--profile] [--fps N]
        [--track NAME]...
      Plays the scene as run does and draws it as the player does (its GPU device, two
      frames in flight; --serial: waiting for each), N frames (600) after S seconds (2),
      a 1/N second step each (60; a fast screen's 240 shows what fixed steps do),
      at 1920x1080 unless --size. Prints the frame rate and where each frame's CPU time
      went (scripts and physics, building the frame, recording and sending it, waiting
      for the GPU), the GPU's time pass by pass (when it takes timestamps), and what was
      asked of the GPU a frame: draws, instances, triangles and the pipelines, bind
      groups and buffers set, for the views' own passes and the shadow maps. --profile
      adds the CPU's named scopes; --json FILE writes the numbers, to compare two builds.
      --camera moves the screen camera along a path as frames does.
      Stutter: the 99th and 99.9th percentiles, the worst frame and how many took over
      twice the median, and the five slowest with where their time went (their scopes).
      --track NAME: how evenly an entity moves from frame to frame (stalls and jumps),
      and each after the first against it (a car against the camera following it).

  place <project> <scene> <model|prefab> [--name N] [--parent P] [--at X,Y,Z]
        [--rotation X,Y,Z] [--scale X,Y,Z] [--component RON]...
      Places a model (an entity per node, with its skeleton and first animation) or a
      prefab's instance in the scene, and saves it. Either is an instance: it follows its
      file when that changes, keeping what was changed in it.

  spawn <project> <scene> <name> [--parent P] [--at X,Y,Z] [--rotation X,Y,Z]
        [--scale X,Y,Z] [--component RON]... [--tag T] [--layer L] [--static FLAGS]
      Adds an entity. Components are written as dump prints them, fields left out keeping
      their defaults: --component 'Collider((size: (2, 1, 0.5)))'. Assets can be named by
      path: \"path:Materials/Red.umat\", \"path:Models/Soldier.glb#m0\".

  set <project> <scene> <entity> [--at X,Y,Z] [--rotation X,Y,Z] [--scale X,Y,Z]
      [--component RON]... [--remove COMPONENT]... [--name N] [--parent P] [--tag T]
      [--layer L] [--static FLAGS] [--active true|false] [--delete]
      Changes an entity (by name, Parent/Child path or id): components added or replaced,
      removed, renamed, moved under another, or deleted.

  scene <project> <scene> [--lighting RON] [--realtime-gi RON]
      Changes the scene's own settings: the lighting fields named (sky, hdri, ambient,
      fog…) or realtime GI's (enabled, spacing, intensity, smoothing), the rest kept:
      --lighting '(sky: Hdri, hdri: \"path:Sky.hdr\", fog: true)'.

  terrain <project> <scene> <entity> [--at X,Y,Z] [--size W,H,L] [--resolution N]
          [--heightmap FILE] [--splat FILE] [--layers RON] [--height-blend B] [--cliffs C]
      Ground on the entity (made, its corner at --at, if there's none of that name): its
      Terrain's data made (Assets/Terrains/<entity>.uterrain) or changed. --size: meters
      across x, high (a heightmap's white) and along z; --resolution: heights a side (a
      power of two plus one); --heightmap: a picture (16-bit PNG, or RAW) of its heights;
      --splat: a square picture of its layers' shares (red the first … alpha the fourth);
      --layers '[(name: \"Grass\", texture: \"path:Textures/Grass.png\", tile_size: 8)]'.

  prefab <project> <scene> <entity> [--path Folder/Name.uprefab]
      Makes a prefab of the entity and what's under it (under Assets/, named after it
      without --path); the entity becomes its instance.

  batch <project> <scene> [FILE]
      Many changes to one scene, read and saved once: each line of FILE (or of the input)
      a place, spawn, set, scene or prefab without its project and scene, quoted as a
      shell would. `#` comments are skipped. If one fails, nothing is saved.

  sync <project> [scene]
      Brings the scenes' placed models and prefab instances up to date with their files,
      keeping what they change, and saves the scenes that changed. (Every command that
      reads a scene does this as it reads it; the editor, when it opens one.)

  build <project> [--output DIR] [--scene SCENE] [--platform windows|linux|macos|web]
      Builds the game as File > Build Settings says (into --output instead of its folder,
      for --platform instead of its platform); without Scenes In Build it starts in --scene,
      else the scene the editor had open last.

  generate <project> <script.luau> [--arg NAME=VALUE]... [--timeout S]
      Runs a generator script once, without a scene, with the scripting API: what it makes
      from code (Mesh.box, Mesh.sweep…, Texture.create) it saves into the project with
      Model.save and texture:save, as models (.glb) and images (.png) that are imported,
      placed and built like any other. The script (from here, or from the project) gets the
      --arg pairs as a table (`local args = ...`), may require the scripts beside it, and
      has S seconds (600). Prints what it logs; exits 1 if it fails.

  impostor <project> <model|prefab> [--output DIR] [--resolution N] [--latitudes N]
           [--longitudes N] [--lod H] [--cull H] [--normals S] [--cutoff A] [--smoothing S]
           [--replace]
  impostor <project> <entity> --scene SCENE [the same options]
      Captures a model or prefab from around it (latitudes by longitudes, 5 by 8 into a
      2048-pixel atlas by default) and makes \"<Name> Impostor.uprefab\" beside it (or in
      --output): a LOD Group with the original as LOD 0 and a card facing the camera as
      LOD 1, below --lod of the screen's height (0.2), culled below --cull (0.01). With
      --scene, an entity of that scene (by name, Parent/Child path or id) and what's under
      it, as placed there, beside the scene. One latitude: a card that only turns about
      the vertical. Made again, it goes beside the last (\"<Name> Impostor 1\"); with
      --replace, over it, keeping its GUIDs (what uses it shows the new one). The card's
      shadow is the view from the light.
      The scenes are brought up to date first (as sync does).

  occlusion <project> <scene> [--cell M] [--resolution N] [--clear] [--plan]
      Bakes the scene's occlusion culling (as Window > Occlusion Culling does): from each
      cell of the space cameras move in (its Occlusion Areas, or round everything static),
      what's marked Static (Occludee) can be seen past what's marked Static (Occluder).
      Writes \"<Scene> Occlusion.uocc\" beside the scene and points the scene at it; --cell
      and --resolution change and keep the scene's settings; --clear stops culling; --plan
      only says what would be baked.

  navmesh <project> <scene> [--radius M] [--height M] [--climb M] [--slope DEG] [--cell M] [--clear]
      Bakes the scene's navmesh (as Window > Navigation does): where Nav Agents can walk,
      from the colliders that don't move (no Rigid Body, or a static one) on the scene's
      navigation layers, its Nav Areas, Nav Links and the Nav Obstacles that carve. Writes
      \"<Scene> NavMesh.unav\" beside the scene and points the scene at it; the flags
      change and keep the scene's settings (the agent's radius and height, the highest step,
      the steepest slope, the cell size); --clear leaves agents nowhere to walk.

  visual convert <script.luau> [--out <file.uscriptgraph>] [--force]
      Turns a Luau game script into a visual script (\"<Script>.uscriptgraph\" beside it):
      its fields, its events and functions as flows of nodes; what has no node (a table,
      a function written inline) kept as Code nodes, its comments as the nodes' notes. The
      script itself is left as it is.
  visual luau <script.uscriptgraph>
      Prints the Luau a visual script is compiled to (what runs, and what errors' lines are).

  probes <project> <scene> [--clear]
      Bakes the scene's reflection probes and light probe groups (as Lighting > Bake
      Reflection Probes and Bake Light Probes do), the scene as it's saved: each enabled,
      active probe's surroundings into \"<Scene> Probes/Probe <id>.uprobe\" beside it, the
      probe pointed at it (a Baked probe reflects it); each Baked group's light, kept in it.
      --clear points the probes at nothing and empties the groups.

  import <project> <model> [--scale S] [--forward -Z|+Z|+X|-X] [--normals import|smooth|flat]
         [--materials true|false] [--bake-scale true|false] [--root-at-origin true|false]
         [--hide PATH]... [--show PATH]...
         [--no-clips] [--clip NAME=SOURCE:START-END]... [--material NAME=MATERIAL]...
      Changes how a model is imported (its .meta): which way it looks, its parts' scales
      put into their meshes (--bake-scale: meshes of their real size alone), its top nodes
      moved to its origin (--root-at-origin: a kit's piece saved away from it), the parts placed
      switched off (by their path, as info lists them), clips cut from its animations, a
      project material in place of one of its own (by the name info shows; NAME= undoes it).
      Placed instances follow at the next sync.

  package export <project> <path>... -o FILE --name N [--author A] [--description D]
                 [--version V] [--icon PICTURE] [--no-dependencies]
      A package (.umbarapkg) of the files and folders named (under Assets/), with what they
      use (materials, textures, meshes, scripts…) unless --no-dependencies, and their .meta
      files: GUIDs travel with them. The icon (PNG, JPEG, WebP…) is made 256 pixels at
      most a side.
  package import <project> <file> [--plan]
      Imports a package: each file new, the same, replacing one (where it is now, if it was
      moved), or in conflict (another asset at its path: left alone). --plan only says so.
      The package is noted in the project's Packages/ folder.
  package list <project>
      The packages imported into the project: name, version, author, files.
  info <project> <asset>    what an asset holds, with references to its parts (a model's
                            meshes #mN with their centre and size, images #tN, materials #matN, skeletons #sN,
                            animations #aN; a sprite sheet's frames #fN)
  guid <project> <path>     the GUID of the asset at a path (under the project or Assets/)
  path <project> <guid>     where asset GUID is
  refs <project> <guid|path>  the assets that refer to one

  new <folder> <name>
      Makes a new project, as the editor does, in <folder>/<name>.

  new-scene <project> <path.uscene> [--empty] [--force]
      A new scene as the editor makes one, under Assets/: a camera, a sun, the
      post-processing volume, a ground plane and a cube (--empty: without the last two).
      --force: over an existing one. It prints what the scene holds.

A scene is its path, or its name (Main for Assets/Scenes/Main.uscene); without one, the
scene the editor had open last.
";

fn main() {
    let all: Vec<String> = std::env::args().skip(1).collect();
    let code = match all.first().map(String::as_str) {
        Some("build") => build::main(&all[1..]),
        Some("generate") => generate::main(&all[1..]),
        Some("impostor") => impostor::main(&all[1..]),
        Some("occlusion") => occlusion::main(&all[1..]),
        Some("navmesh") => navmesh::main(&all[1..]),
        Some("visual") => visual::main(&all[1..]),
        Some("probes") => probes::main(&all[1..]),
        Some("package") => package::main(&all[1..]),
        Some("check") => check::main(&all[1..]),
        Some("dump") => dump::main(&all[1..]),
        Some("run") => run::main(&all[1..], false),
        Some("smoke") => smoke::main(&all[1..]),
        Some("shot") => run::main(&all[1..], true),
        Some("frames") => frames::main(&all[1..]),
        Some("bench") => bench::main(&all[1..]),
        Some("place") => edit::place_cmd(&all[1..]),
        Some("spawn") => edit::spawn_cmd(&all[1..]),
        Some("set") => edit::set_cmd(&all[1..]),
        Some("scene") => edit::scene_cmd(&all[1..]),
        Some("terrain") => edit::terrain_cmd(&all[1..]),
        Some("prefab") => edit::prefab_cmd(&all[1..]),
        Some("batch") => edit::batch_cmd(&all[1..]),
        Some("sync") => edit::sync_cmd(&all[1..]),
        Some("import") => edit::import_cmd(&all[1..]),
        Some("info") => refs::info(&all[1..]),
        Some("guid") => refs::guid(&all[1..]),
        Some("path") => refs::path(&all[1..]),
        Some("refs") => refs::refs(&all[1..]),
        Some("new") => refs::new(&all[1..]),
        Some("new-scene") => refs::new_scene(&all[1..]),
        None | Some("help" | "--help" | "-h") => {
            print!("{USAGE}");
            0
        }
        Some(other) => {
            eprintln!("umbara-cli: no command {other:?} (umbara-cli help)");
            2
        }
    };
    std::process::exit(code);
}
