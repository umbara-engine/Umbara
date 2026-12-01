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
               [--watch NAME]... [--shot PNG] [--size WxH] [--edit FILE]... [--dump] [--quiet]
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
lines. A scene a script loads (`Scene.load`) takes over, as in the game. `run` exits with 1
when a script failed. `--edit` changes a copy of the scene first, as for `shot`.

## shot

```text
umbara-cli shot <project> [scene] -o PNG [--size WxH[,WxH…]] [--edit FILE]... [--ui-only]
```

The scene as the game shows it when it starts: its first two frames played (the scripts
started, the animation posed), then its cameras drawn and its interface over them. Only
warnings and errors from the scripts are printed; it exits with 1 when a script failed.

To look at an interface's layout:

- **Several sizes** (`--size 1920x1080,1280x720,2560x1080`, or `--size` again): a PNG each,
  named with its size (`hud-1920x1080.png`), to see the anchors at work on other screens.
- **`--edit FILE`**: [batch](#changing-scenes) lines (`set`, `spawn`, `place`, `scene`) applied to the
  scene as it's loaded, in memory: its file stays as it is. A state to look at (a gauge's
  fill at 0.8, a panel moved, a text that's long), or a layout tried before it's made.
- **`--ui-only`**: the interface alone over grey, without drawing the world (quicker).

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

## Changing scenes

```text
umbara-cli new-scene <project> <path.uscene> [--force]
umbara-cli place <project> <scene> <model|prefab> [--name N] [--parent P] [--at X,Y,Z]
                 [--rotation X,Y,Z] [--scale X,Y,Z] [--component RON]...
umbara-cli spawn <project> <scene> <name> [--parent P] [--at X,Y,Z] [--rotation X,Y,Z]
                 [--scale X,Y,Z] [--component RON]... [--tag T] [--layer L]
umbara-cli set <project> <scene> <entity> [--at X,Y,Z] [--rotation X,Y,Z] [--scale X,Y,Z]
               [--component RON]... [--remove COMPONENT]... [--name N] [--parent P]
               [--tag T] [--layer L] [--static FLAGS] [--active true|false] [--delete]
umbara-cli scene <project> <scene> [--lighting RON]
umbara-cli prefab <project> <scene> <entity> [--path Folder/Name.uprefab]
umbara-cli batch <project> <scene> [FILE]
```

Each saves the scene when it's done, as the editor would have saved it.

- `new-scene` makes a scene as *File > New Scene* does (a camera, a light), under `Assets/`;
  `--force` writes over one that's there, keeping its GUID.
- `place` puts a model in (an entity for each of its nodes, its skeleton and its first
  animation, as dragging it into the Scene view does) or a prefab's instance. Either is an
  instance: it follows its file when that changes, keeping what `set` changed in it.
- `spawn` adds an entity; `set` changes one. An entity is named by its name, by its path
  from the top (`Player/Soldier/Hips`) or by its id, as `dump` prints them.
- `scene` changes the scene's own settings: `--lighting` names the lighting fields to change
  (sky, its HDRI, ambient light, reflections, fog), as the scene file writes them; the others
  keep their values: `--lighting '(sky: Hdri, hdri: "path:Skies/Day.hdr", fog: true)'`.
- `prefab` makes a prefab of an entity and everything under it, as *Create Prefab* does: the
  file under `Assets/` (named after the entity, or `--path`), the entity its instance.
- `batch` makes many changes to one scene, reading and saving it once (a scene of thousands
  of entities takes a second or more to read): each line of FILE, or of the input without one,
  is a `place`, `spawn`, `set`, `scene` or `prefab` without its project and scene, quoted as
  a shell would (`'…'` as it is, `"…"` with `\"` inside). Lines starting with `#` are
  comments. If a line fails, it says which and nothing is saved.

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
first.

## build

```text
umbara-cli build <project> [--output DIR] [--scene SCENE] [--platform windows|linux|macos|web]
```

Builds the game as *File > Build Settings* says: for its platform (or `--platform`), into
its folder (or `--output`). It starts in the first of *Scenes In Build*; with none, in `--scene` or the
scene the editor had open last. It prints what the pak holds, largest first, and where the
game is. The scenes are brought up to date first, as `sync` does. The player it copies is
looked for beside `umbara-cli`, as the editor looks beside itself.

## impostor

```text
umbara-cli impostor <project> <model|prefab> [--output DIR] [--resolution N] [--latitudes N]
                    [--longitudes N] [--lod H] [--cull H] [--normals S] [--cutoff A] [--smoothing S]
```

Makes a model or prefab's impostor as *Window > Impostor Generator* does: its atlases
(`--resolution` pixels across, 2048; `--latitudes` by `--longitudes` views, 5 by 8), its
material and `<Name> Impostor.uprefab`, a LOD Group with the original as LOD 0 and the card as
LOD 1 below `--lod` of the screen's height (0.2), culled below `--cull` (0.01). They go beside
the source, or in `--output` (under the project). It needs a GPU. See
[Impostors](concepts/rendering.md#impostors).

## occlusion

```text
umbara-cli occlusion <project> <scene> [--cell M] [--resolution N] [--clear] [--plan]
```

Bakes the scene's occlusion culling as *Window > Occlusion Culling* does, into `<Scene>
Occlusion.uocc` beside the scene, and points the scene at it. `--cell` (meters) and
`--resolution` (pixels) change the scene's settings and are kept; `--clear` stops culling;
`--plan` only says what would be baked (occluders, occludees, cells). It needs a GPU. See
[Occlusion culling](concepts/rendering.md#occlusion-culling).

## import

```text
umbara-cli import <project> <model> [--scale S] [--forward -Z|+Z|+X|-X]
                 [--normals import|smooth|flat] [--materials true|false]
                 [--bake-scale true|false] [--hide PATH]... [--show PATH]... [--no-clips] [--clip NAME=SOURCE:START-END]...
                 [--material NAME=MATERIAL]...
```

Changes how a model is imported (its `.meta`), as its import settings in the Inspector do, and
prints them. Parts are named by their path from the model's top, as `info` lists them;
`--clip Crouched=Duck:0.4-1.0` cuts a clip named *Crouched* from *Duck*'s 0.4 to 1.0 seconds.
`--material Paint=Materials/Car.umat` uses the project's material in place of the file's
*Paint* (the names `info` shows after each material); `--material Paint=` gives it back.
`--bake-scale true` puts its parts' scales into their meshes (*Bake Scale*).
Placed instances follow at the next `sync` (or any command that reads their scene).

## info

```text
umbara-cli info <project> <asset>
```

What an asset holds, with the references to its parts: a model's meshes (`#m0`), images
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
umbara-cli package import <project> <file> [--plan]
umbara-cli package list <project>
```

[Packages](concepts/packages.md) from the command line. `export` writes a `.umbarapkg` of the
files and folders named (under `Assets/`) with what they use, unless `--no-dependencies`
(the version is `1.0.0` without `--version`; the icon, a PNG, JPEG, WebP… picture, is made
256 pixels at most a side, as the editor makes it). `import` says what each file
does (new, same, replaces, conflict) and imports it (`--plan`: only says); `list` prints the
packages imported into the project.

```text
umbara-cli package export MyGame Characters/Knight.uprefab -o Knight.umbarapkg --name Knight --version 1.2.0
umbara-cli package import OtherGame Knight.umbarapkg
```

## new

```text
umbara-cli new <folder> <name>
```

Makes a new project in `<folder>/<name>`, as the editor's *New Project* does.
