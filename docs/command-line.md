# The command line

`umbara-cli` works on a project without the editor: it checks it, shows what a scene holds,
changes scenes, plays a scene without a window (with input played back), captures what the
game shows and builds it. It's what a build server, a script or an AI agent uses to make a
change and know whether it works.

A project is given by its folder (or any folder inside it). A scene is given by its path
(`Assets/Scenes/Level.uscene`, or relative to `Assets/`) or by its name (`Level`); without
one, the scene the editor had open last.

## check

```text
umbara-cli check <project> [--no-types] [--strict]
```

Reads every asset as the editor and the game would, and prints what's wrong as
`file:line: level: what`:

- scenes, prefabs, materials, animation clips, animator controllers, post-processing
  profiles, physics materials, settings and input actions that don't parse;
- references to assets that don't exist, or to parts an asset doesn't have (a model's mesh,
  image, material, skin or animation; a sprite sheet's frame);
- scripts that don't compile and, when **luau-lsp** is found (on the `PATH`, or named by the
  `UMBARA_LUAU_LSP` environment variable), their types checked against the engine's API
  (type errors fail; lints such as an unused variable are warnings);
- shaders and shader graphs that don't validate;
- models and images that can't be imported, and what a model's import warned about.

It exits with 1 when there are errors (with `--strict`, warnings too), 0 otherwise.

## dump

```text
umbara-cli dump <project> [scene] [--no-components]
```

The scene's entities as an indented tree, each with its id, tag and layer, and its
components below it: the transform with its rotation in degrees, the rest as they're saved,
each asset reference followed by the file it is (`"3fa9…" ‹Assets/Materials/Red.umat›`).

## run

```text
umbara-cli run <project> [scene] [--seconds S] [--fps N] [--input SPEC]
               [--watch NAME]... [--shot PNG] [--size WxH] [--stats] [--edit FILE]... [--dump]
               [--quiet]
```

Plays the scene as Play does in the editor (scripts, physics, animation, the interface;
sound is left out) for `S` seconds (3 by default) at a fixed step of `1/N` seconds (60 by
default), and prints what the scripts log, each line with the game time:

```text
[  1.02s] info: picked up the key
[  2.00s] Player: position (3.10, 0.00, -4.52) rotation (0, 92, 0)
```

`--input` plays input back, a `;`-separated list of:

| Entry | Meaning |
|---|---|
| `KEY@T0-T1` | A key or mouse button held from T0 to T1 seconds: `w`, `space`, `shift`, `mouse0` (the left button), `mouse1`… |
| `KEY@T` | Pressed for one frame at T. |
| `look=DX,DY@T0-T1` | The mouse moved by DX, DY points each frame (up is positive Y), as when looking around. |
| `pointer=X,Y@T` | The pointer at X, Y (points from the top left of a `--size` screen) from T on. |

Actions bound to those keys and buttons follow, as they do in the game.

`--watch NAME` (as many as wanted) prints where that entity is each second and at the end.
`--dump` prints the scene's tree when the run ends, `--shot PNG` captures the game's view
then (at `--size`, 1280 × 720 by default; particle systems with the particles they had,
their last seconds replayed for the capture), and `--quiet` leaves out the scripts' info
lines. A scene a script loads (`Scene.load`) takes over, as in the game; it is found as the
game finds it, by its file's name alone (`Level`, not `Scenes/Level.uscene`), and a name the
game wouldn't find is an error. `run` exits with 1 when a script failed. `--edit` changes a copy of the scene first, as for `shot`.

`--stats` with `--shot` prints what the captured frame drew, as the game draws it (static
batches made): the objects in its cameras' views and their triangles, how many objects baked
occlusion culling left out, the static batches, and the ten heaviest meshes in view:

```text
drawn: 730 objects, 831332 triangles in view; occlusion culling left out 10; 337 static batches of 670 entities
      32414 triangles     2×  e4af8d729edc17940a9d92649f1d65b7#m0
      28390 triangles     1×  static-batch:394
```

## smoke

```text
umbara-cli smoke <project>
```

The project's own tests: the commands in its `smoke.txt` (at the project's root), run in
turn on it, a line each. `check`, `run`, `shot`, `dump`, `refs` and `build` work, with their
arguments as on the command line, without the project, quoted as a shell would (`'…'` as it
is, `"…"` with `\"` inside). They run in the project's folder, wherever the smoke is run
from: the files a line names (`--edit Source/shots/a.edit`, `-o Library/shot.png`) are the
project's. Each passes when it exits with 0 and its output has what's asked of it:

- `expect TEXT` (under a command): a line it printed has `TEXT`; several are looked for in
  their order;
- `never TEXT`: no line it printed has `TEXT`.

```text
# smoke.txt: the game starts, takes a shot and scores without a warning.
check
run Main --seconds 4 --input "space@1-1.2"
expect Ball launched
expect Scored
never warning:
```

It prints `ok` or `FAIL` for each with the time it took (and, for a failure, why and the
end of what it printed), and exits with 1 when one failed. A build server can run every
game's `smoke.txt` after each change to the engine.

## shot

```text
umbara-cli shot <project> [scene] -o PNG [--size WxH[,WxH…]] [--edit FILE]... [--ui-only]
                [--stats]
```

The scene as the game shows it when it starts: its first two frames played (the scripts
started, the animation posed), then its cameras drawn and its interface over them (with
[realtime global illumination](concepts/lighting.md#realtime-global-illumination), its light
settled first). Only
warnings and errors from the scripts are printed; it exits with 1 when a script failed.

To look at an interface's layout:

- **Several sizes** (`--size 1920x1080,1280x720,2560x1080`, or `--size` again): a PNG each,
  named with its size (`hud-1920x1080.png`), to see the anchors at work on other screens.
- **`--edit FILE`**: [batch](#changing-scenes) lines (`set`, `spawn`, `place`, `scene`) applied to the
  scene as it's loaded, in memory: its file stays as it is (so `prefab` and `terrain`, which
  write files of their own, aren't taken). A state to look at (a gauge's
  fill at 0.8, a panel moved, a text that's long), or a layout tried before it's made.
- **`--ui-only`**: the interface alone over grey, without drawing the world (quicker).
- **`--stats`**: what the frame drew, as for [`run`](#run).

```text
# hud-redline.txt
set Canvas/GameUI/Tacho/Fill --component 'UiImage((fill_amount: 0.7))'
set Canvas/GameUI/Tacho/Speed --component 'UiText((text: "287"))'
```

```text
umbara-cli shot . Track --edit hud-redline.txt --size 1920x1080,1280x1024 --ui-only -o hud.png
```

`set --component` replaces the whole component (fields left out take their defaults): name
the ones the look needs.

## frames

```text
umbara-cli frames <project> [scene] -o DIR [--frames N] [--fps N] [--warmup S] [--size WxH]
                  [--scale S] [--upscaler point|bilinear|dittosr] [--sharpness K]
                  [--aa none|fxaa|smaa|taa] [--camera PATH | --orbit X,Y,Z,R,H[,DEG]]
                  [--input SPEC] [--edit FILE]... [--reference K] [--far X,Y,W,H]
                  [--crop X,Y,W,H] [--sheet] [--anim] [--no-png] [--gpu-times] [--fg]
```

What one shot can't show: temporal anti-aliasing and upscaling at work. The scene is played
as [`run`](#run) plays it, at a fixed step (`--fps`, 60), and after `--warmup` seconds (1) its
view is recorded, `--frames` of them (60), without the interface: `DIR/frame_0000.png`...
Every frame follows from the time alone, so a recording is the same each time.

- **The look**: `--scale` (the render scale), `--upscaler`, `--sharpness` and `--aa` replace
  the screen camera's own, to compare them on the same frames.
- **The camera**: `--camera 'T:X,Y,Z>X,Y,Z; ...'` moves it, where the eye is and the point it
  looks at, at T seconds from the first frame recorded, eased between and held after the
  last. `--orbit X,Y,Z,R,H` circles the point X,Y,Z instead, R meters from it and H above,
  as a right stick turns a game's camera: pushed, held, eased off, pushed again, back the other
  way, at up to DEG degrees a second (150), rising and falling a little. Without either the
  scene's scripts (and `--input`, `--edit`) move it.
- **`--reference K`**: each frame drawn again at K x K the size, natively and without
  anti-aliasing, and averaged down (in linear light): what the image would be with all the
  samples it could want (`DIR/reference_0000.png`...).
- **`--sheet`**: the first 8 frames and the heat map side by side (`sheet.png`); **`--anim`**:
  an animated PNG of them all (`anim.png`); **`--crop X,Y,W,H`**: of that part only, made
  bigger when it's small. **`--no-png`**: no frames written, only the measures.
- **`--gpu-times`**: nothing read back or written; the GPU's time for each pass, mean and
  median, with two frames in flight as the player has them (on adapters that can time them).
- **`--fg`**: [frame generation](concepts/rendering.md#frame-generation). Every other frame
  is made from the frames either side (`DIR/generated_0001.png`...) and also drawn, by a
  renderer of its own, at its moment (`between_0001.png`...); each made one is measured
  against it, over the whole image and over the contours (within 6 pixels of where the
  motion jumps: an outline against what's behind), next to blending the two frames and to
  showing the first again. Printed and written to `framegen.json`; `framegen_error.png`
  shows where the made frames are off (white at 24 steps) and, with `--sheet`,
  `framegen_sheet.png` the first four drawn, made and their difference (x 4) side by side.
  With `--gpu-times`, frame generation's passes are timed too.

It measures how steady the frames are, in luma steps (0 to 255), over the whole image, its
edges, its far part (`--far`, in pixels; the upper half unless given) and the edges there:

| Measure | What it is |
|---|---|
| flicker | the mean change from one frame to the next |
| shimmer | how far each frame is from the mean of the frames either side: what goes back and forth, without the steady change of things moving on |
| excess | the flicker the reference doesn't have |
| ref shimmer | the reference's own (drawn without anti-aliasing, it shimmers in motion too) |
| error, PSNR | against the reference |
| sharpness | the image's gradients over the reference's: below 1 blurrier, above 1 sharper or noisier |
| spread | each pixel's standard deviation over the frames (of its difference from the reference) |

They're printed and written to `metrics.json`; `flicker.png` shows where the image shimmers
(white at 16 steps).

```text
umbara-cli frames . Track --scale 0.67 --upscaler dittosr --reference 2 --frames 40 -o runs/d67 --sheet --crop 900,300,320,180
umbara-cli frames . Track --scale 0.67 --upscaler dittosr --gpu-times --frames 300 -o runs/t
umbara-cli frames . Garage --orbit 0,0.6,0,7,1.2 --fg --frames 240 -o runs/fg
```

## bench

```text
umbara-cli bench <project> [scene] [--frames N] [--warmup S] [--size WxH] [--camera PATH]
                 [--input SPEC] [--edit FILE]... [--json FILE] [--serial] [--profile]
```

How fast a scene runs, and why. It's played as [`run`](#run) plays it and drawn as the
player draws it: the player's GPU device, two frames in flight (`--serial`: waiting for each
frame instead). After `--warmup` seconds (2), `--frames` frames (600) are measured at
`--size` (1920x1080):

- the frame rate, and each frame's CPU time by part: **update** (scripts, physics,
  animation), **build** (gathering what the cameras see), **draw** (recording the GPU's work
  and sending it) and **wait** (for the GPU, when it's the slower);
- the GPU's time pass by pass, on adapters that can time them;
- what was asked of the GPU a frame, for the views' own passes (`main`) and the shadow maps:
  draws, the calls that made them (a multi-draw is one call), instances, triangles, and how
  many pipelines, bind groups and buffers were set; the views drawn, the
  pipeline-and-material groups of the opaque passes and the objects GPU occlusion culling
  left out.

`--profile` adds the CPU's named scopes (as the editor's Profiler shows them). `--json FILE`
writes the numbers, to compare two builds of the engine on the same scene: run each a few
times, alternating, as the GPU's clocks change from run to run. `--camera` moves the screen
camera along a path, as [`frames`](#frames) does, so every run sees the same.

```text
umbara-cli bench . Demo --frames 900 --json before.json
```

## Changing scenes

```text
umbara-cli new-scene <project> <path.uscene> [--empty] [--force]
umbara-cli place <project> <scene> <model|prefab> [--name N] [--parent P] [--at X,Y,Z]
                 [--rotation X,Y,Z] [--scale X,Y,Z] [--component RON]...
umbara-cli spawn <project> <scene> <name> [--parent P] [--at X,Y,Z] [--rotation X,Y,Z]
                 [--scale X,Y,Z] [--component RON]... [--tag T] [--layer L]
umbara-cli set <project> <scene> <entity> [--at X,Y,Z] [--rotation X,Y,Z] [--scale X,Y,Z]
               [--component RON]... [--remove COMPONENT]... [--name N] [--parent P]
               [--tag T] [--layer L] [--static FLAGS] [--active true|false] [--delete]
umbara-cli scene <project> <scene> [--lighting RON] [--realtime-gi RON]
umbara-cli terrain <project> <scene> <entity> [--at X,Y,Z] [--size W,H,L] [--resolution N]
                   [--heightmap FILE] [--splat FILE] [--layers RON] [--height-blend B]
                   [--cliffs C]
umbara-cli prefab <project> <scene> <entity> [--path Folder/Name.uprefab]
umbara-cli batch <project> <scene> [FILE]
```

Each saves the scene when it's done, as the editor would have saved it.

- `new-scene` makes a scene as *File > New Scene* does, under `Assets/`: *Main Camera*,
  *Directional Light*, *Post Process Volume* (with the project's first profile), a *Ground*
  plane and a *Cube*, and prints them. `--empty` leaves out the ground and the cube (for a
  scene that brings its own ground); `--force` writes over one that's there, keeping its GUID.
  A path that leads out of `Assets/` is refused.
- `terrain` gives an entity ground (made, its corner at `--at`, if the scene has none of
  that name): its Terrain's data, made as `Assets/Terrains/<entity>.uterrain` or changed
  where it is (its GUID kept). `--size` is meters across x, high (a heightmap's white) and
  along z; `--resolution` the heights a side (a power of two plus one: 129, 257, 513…);
  `--heightmap` a picture (a 16-bit PNG keeps its precision) or RAW 16-bit heights;
  `--splat` a square picture of the layers' shares (red the first layer, green the second,
  blue the third, alpha the fourth); `--layers` the layers, as RON:
  `'[(name: "Grass", texture: "path:Textures/Grass.png", tile_size: 8), (name: "Rock")]'`.
- `place` puts a model in (an entity for each of its nodes, its skeleton and its first
  animation, as dragging it into the Scene view does) or a prefab's instance. Either is an
  instance: it follows its file when that changes, keeping what `set` changed in it.
- `spawn` adds an entity; `set` changes one. An entity is named by its name, by its path
  from the top (`Player/Soldier/Hips`) or by its id, as `dump` prints them. `--remove` takes
  a component's name as `--component` and `dump` write it (`Scripts`, `MeshRenderer`) or as
  the Inspector shows it (`Script`, `"Mesh Renderer"`).
- `scene` changes the scene's own settings: `--lighting` names the lighting fields to change
  (sky, its HDRI, ambient light, reflections, fog), as the scene file writes them; the others
  keep their values: `--lighting '(sky: Hdri, hdri: "path:Skies/Day.hdr", fog: true)'`;
  `--realtime-gi` the same for realtime global illumination's (`enabled`, `mode`, `spacing`,
  `intensity`, `smoothing`): `--realtime-gi '(enabled: false)'`.
- `prefab` makes a prefab of an entity and everything under it, as *Create Prefab* does: the
  file under `Assets/` (named after the entity, or `--path`), the entity its instance.
- `batch` makes many changes to one scene, reading and saving it once (a scene of thousands
  of entities takes a second or more to read): each line of FILE, or of the input without one,
  is a `place`, `spawn`, `set`, `scene`, `terrain` or `prefab` without its project and scene,
  quoted as a shell would (`'…'` as it is, `"…"` with `\"` inside). Lines starting with `#`
  are comments. If a line fails, it says which and nothing is saved: the prefabs and
  terrains lines before it wrote are put back as they were.

```text
# trees.txt: umbara-cli batch . Level trees.txt
spawn Trees
place Models/Tree.fbx --parent Trees --name "Tree 1" --at 12,0,-40 --rotation 0,35,0
place Models/Tree.fbx --parent Trees --name "Tree 2" --at 18,0,-44 --scale 1.2,1.2,1.2
scene --lighting '(fog: true, fog_density: 0.004)'
```

Rotations are in degrees. A component is written as `dump` prints it, its fields in any
order and those left out at their defaults; it's added, or replaces the one there:

```sh
umbara-cli spawn . Level "Wall" --at 0,0.5,-3 --scale 3,1,0.4 --tag Cover \
  --component 'MeshRenderer((mesh: "builtin:cube", color: (r: 0.5, g: 0.5, b: 0.5)))' \
  --component 'Collider((fit_to_mesh: true))'
umbara-cli set . Level "Main Camera" \
  --component 'Scripts((slots: [(script: "path:Scripts/Follow.luau", enabled: true, fields: [])]))'
```

An asset can be named by its path instead of its GUID, `"path:Scripts/Follow.luau"`, and a
part of it after `#`: `"path:Models/Soldier.glb#m0"` (`info` lists a model's parts). The
built-in meshes are `builtin:cube`, `builtin:sphere`, `builtin:capsule`, `builtin:cylinder`
and `builtin:plane`. An entity field is `Entity(Some((ID)))`, the id `dump` prints, or the
entity by name (or by a `Parent/Child` path) in quotes after `entity:`:
`Joint((connected: "entity:Anchor"))`, `Entity(Some("entity:Rig/Target"))`.

## sync

```text
umbara-cli sync <project> [scene]
```

Brings placed models and prefab instances up to date with their files (what's new comes
in, what's gone goes, what the scene changed in them stays) and saves the scenes that
changed: that scene, or all of them. Every command that reads a scene does this as it reads
it, as the editor does when it opens one; `sync` is for writing it down, and `build` does it
first. A scene that can't be read is said (and `sync` exits with 1), the others still
brought up to date; `build` only stops for it if the build has it.

## build

```text
umbara-cli build <project> [--output DIR] [--scene SCENE] [--platform windows|linux|macos|web]
```

Builds the game as *File > Build Settings* says: for its platform (or `--platform`), into
its folder (or `--output`). It starts in the first of *Scenes In Build*; with none, in `--scene` or the
scene the editor had open last. It prints what the pak holds, largest first, and where the
game is. The scenes are brought up to date first, as `sync` does. The player it copies is
looked for beside `umbara-cli`, as the editor looks beside itself.

## generate

```text
umbara-cli generate <project> <script.luau> [--arg NAME=VALUE]... [--timeout S]
```

Runs a generator script once, without a scene, with the scripting API: the meshes and
textures it makes from code (`Mesh.box`, `Mesh.sweep`, `Texture.create`…) it saves into the
project with `Model.save` and `texture:save`, as models (`.glb`) and images (`.png`) that are
imported, placed in scenes and built like any other. The script's path is from where the
command runs, or from the project. It gets the `--arg` pairs as a table (`local args = ...`),
may `require` the scripts beside it, and has S seconds (600). What it prints is printed; it
exits 1 if the script fails. A model saved again keeps its GUID, so the scenes that placed it
follow. See [Meshes and textures from code](scripting/meshes-and-textures.md).

```text
umbara-cli generate . Source/Generate/Track.luau --arg seed=7
umbara-cli place . Race Models/Track/Straight.glb --at 0,0,-32
```

## impostor

```text
umbara-cli impostor <project> <model|prefab> [--output DIR] [--resolution N] [--latitudes N]
                    [--longitudes N] [--lod H] [--cull H] [--normals S] [--cutoff A] [--smoothing S]
                    [--replace]
umbara-cli impostor <project> <entity> --scene SCENE [the same options]
```

Makes a model or prefab's impostor as *Window > Impostor Generator* does: its atlases
(`--resolution` pixels across, 2048; `--latitudes` by `--longitudes` views, 5 by 8), its
material and `<Name> Impostor.uprefab`, a LOD Group with the original as LOD 0 and the card as
LOD 1 below `--lod` of the screen's height (0.2), culled below `--cull` (0.01). They go beside
the source, or in `--output` (under the project). Made again, it goes beside the last one
(`<Name> Impostor 1.uprefab` and its folder); `--replace` makes it over the last one instead,
keeping its GUIDs, so the scenes and prefabs using it show the new one. It needs a GPU. See
[Impostors](concepts/rendering.md#impostors).

With `--scene`, it captures an entity of that scene (by name, `Parent/Child` path or id) and
what's under it, posed and dressed as it is there, and makes its files beside the scene. With
`--latitudes 1` the views go round the horizon only, and the card only turns about the
vertical: for people and trees seen from the ground.

```sh
umbara-cli impostor . "Crowd/Marshal 1" --scene Track --latitudes 1 --longitudes 16 --resolution 1024
```

## occlusion

```text
umbara-cli occlusion <project> <scene> [--cell M] [--resolution N] [--clear] [--plan]
```

Bakes the scene's occlusion culling as *Window > Occlusion Culling* does, into `<Scene>
Occlusion.uocc` beside the scene, and points the scene at it. `--cell` (meters) and
`--resolution` (pixels) change the scene's settings and are kept; `--clear` stops culling;
`--plan` only says what would be baked (occluders, occludees, cells). It needs a GPU. See
[Occlusion culling](concepts/rendering.md#occlusion-culling).

## navmesh

```text
umbara-cli navmesh <project> <scene> [--radius M] [--height M] [--climb M] [--slope DEG] [--cell M] [--clear]
```

Bakes the scene's navmesh as *Window > Navigation* does, into `<Scene> NavMesh.unav` beside
the scene, and points the scene at it. `--radius`, `--height`, `--climb` (the highest step),
`--slope` (degrees) and `--cell` (the cell's width, meters) change the scene's settings and
are kept; `--clear` takes the navmesh away. It says how many tiles and polygons it made and
how long it took. See [Navigation](concepts/navigation.md).

## visual

```text
umbara-cli visual convert <script.luau> [--out <file.uscriptgraph>] [--force]
umbara-cli visual luau <script.uscriptgraph>
```

`convert` turns a Luau game script into a visual script, as **Convert to Visual Script** in
the Project panel does: `<Script>.uscriptgraph` beside it (or `--out`), never over a file
that's there unless `--force`. It's written only if the Luau it makes compiles, and it says
how many nodes, links and fields it has and how much was kept as Code nodes. The script is
left as it is. `luau` prints the Luau a visual script is compiled to: what runs, and what
the line numbers of its errors count. See [Visual scripting](scripting/visual-scripting.md).

## probes

```text
umbara-cli probes <project> <scene> [--clear]
```

Bakes the scene's reflection probes and light probe groups as **Bake Reflection Probes**
and **Bake Light Probes** in *Window > Lighting* do, the scene as it's saved (a scene changed
from one moment to the next, a set that moves, is lit as the one saved): each enabled,
active probe's surroundings into `<Scene> Probes/Probe <id>.uprobe` beside the scene, each
probe pointed at its own (a **Baked** probe reflects it; a Realtime one keeps capturing its
own; one with an **Image** is baked from that panorama), and each enabled, active **Baked**
light probe group's light, kept in the group.
`--clear` points the probes at nothing and empties the groups. It needs a GPU. See
[Reflection probes](concepts/lighting.md#reflection-probes) and
[Light probes](concepts/lighting.md#light-probes).

## import

```text
umbara-cli import <project> <model> [--scale S] [--forward -Z|+Z|+X|-X]
                 [--normals import|smooth|flat] [--materials true|false]
                 [--bake-scale true|false] [--root-at-origin true|false]
                 [--hide PATH]... [--show PATH]... [--no-clips] [--clip NAME=SOURCE:START-END]...
                 [--material NAME=MATERIAL]...
```

Changes how a model is imported (its `.meta`), as its import settings in the Inspector do, and
prints them. Parts are named by their path from the model's top, as `info` lists them;
`--clip Crouched=Duck:0.4-1.0` cuts a clip named *Crouched* from *Duck*'s 0.4 to 1.0 seconds.
`--material Paint=Materials/Car.umat` uses the project's material in place of the file's
*Paint* (the names `info` shows after each material); `--material Paint=` gives it back.
`--bake-scale true` puts its parts' scales into their meshes (*Bake Scale*).
`--root-at-origin true` moves its top nodes (and their animation) to the model's origin (*Root
At Origin*): a kit's piece saved away from it then sits where it's placed. `place` says when a
model's top node stands further from its origin than half its size.
Placed instances follow at the next `sync` (or any command that reads their scene).

## info

```text
umbara-cli info <project> <asset>
```

What an asset holds, with the references to its parts: a model's meshes (`#m0`, with where
their vertices are in their own space: centre and size), images
(`#t0`), materials (`#mat0`), skeletons (`#s0`) and animations (`#a0`, with their length),
and its parts (the nodes with meshes, by path, those its import settings hide marked); a
sprite sheet's frames (`#f0`).

## guid, path, refs

```text
umbara-cli guid <project> <path>        the GUID of the asset at a path
umbara-cli path <project> <guid>        where the asset with that GUID is
umbara-cli refs <project> <guid|path>   the assets that refer to it, and on which lines
```

## package

```text
umbara-cli package export <project> <path>... -o FILE --name N [--author A]
                   [--description D] [--version V] [--icon PICTURE] [--no-dependencies]
                   [--project-settings]
umbara-cli package import <project> <file> [--plan] [--replace-conflicts] [--project-settings]
umbara-cli package list <project>
```

[Packages](concepts/packages.md) from the command line. `export` writes a `.umbarapkg` of the
files and folders named (under `Assets/`) with what they use, unless `--no-dependencies`
(the version is `1.0.0` without `--version`; the icon, a PNG, JPEG, WebP… picture, is made
256 pixels at most a side, as the editor makes it; `--project-settings`: the project's
tags, layers, input actions, graphics and physics settings and Build Settings go with it, for
a whole game). `import` says what each file does (new, same, replaces, conflict) and imports
it (`--plan`: only says). A conflict (another asset at a file's path) is left alone and the
package's project settings aren't taken, unless `--replace-conflicts` and `--project-settings`;
a project as `new` made it takes both, so a game's package makes it that game. `list` prints
the packages imported into the project.

```text
umbara-cli package export MyGame Characters/Knight.uprefab -o Knight.umbarapkg --name Knight --version 1.2.0
umbara-cli package import OtherGame Knight.umbarapkg
umbara-cli package export MyGame Scenes Scripts Settings -o MyGame.umbarapkg --name MyGame --project-settings
umbara-cli new . Copy && umbara-cli package import Copy MyGame.umbarapkg
```

## new

```text
umbara-cli new <folder> <name>
```

Makes a new project in `<folder>/<name>`, as the editor's *New Project* does: its starter
scene and script, `.gitignore`, `.gitattributes` and an `AGENTS.md` for coding agents.
