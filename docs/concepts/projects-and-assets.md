# Projects and assets

## The project folder

A project is a folder:

```text
MyGame/
├── umbara.toml      the project: its build settings, tags and layers, and which settings assets it uses
├── Assets/          everything the game uses: scenes, scripts, models, textures, materials…
│   └── Settings/    the project's settings assets: input, graphics, physics, post-processing
├── Packages/        the packages imported into it (see Packages)
├── Library/         what the editor keeps for itself (caches, types for script editors)
└── Builds/          where exported games go
```

Only `umbara.toml`, `Assets/` and `Packages/` need to be kept under version control; `Library/` and
`Builds/` are made again when needed.

## Settings assets

The project's settings are assets, in `Assets/Settings/` for a new project:

| File | What it holds |
|---|---|
| `Input.uinput` | The input actions and their bindings. |
| `Graphics.ugraphics` | The [graphics settings](rendering.md#graphics-settings), and the default post-processing profile. |
| `Physics.uphysics` | Gravity, the fixed step and the [layer collision matrix](physics.md#layers-and-the-collision-matrix). |
| `Post Process.upost` | A [post-processing profile](cameras-and-post-processing.md#post-processing): the main scene's global volume and the graphics settings' default use it. |

**Edit > Project Settings** edits the ones the project uses, and chooses them: a project can
keep several (*Graphics Low* and *Graphics High*, a profile per level) and switch between them.
Selecting any of them in the Project panel edits it in the Inspector too. More are made from
**Create** in the Project panel.

New projects go in **Umbara Projects** inside your Documents folder by default (on Linux, the
XDG documents folder); the New Project dialog can put them anywhere.

## Assets and their `.meta` files

Every file in `Assets/` is an **asset**. Next to each one the editor writes a `.meta` file
holding its **GUID**, a unique identifier. Scenes, materials and scripts refer to assets by
GUID, not by path, so you can rename and move files freely: keep the `.meta` with its file
(the Project panel does this for you) and nothing breaks. Under version control, commit the
`.meta` files too: see [Version control](version-control.md).

| Kind | Extensions | What it is |
|---|---|---|
| Scene | `.uscene` | A world: its entities and its lighting settings. |
| Prefab | `.uprefab` | Entities saved to be placed in scenes many times. |
| Script | `.luau` | A game script for entities. |
| Material | `.umat` | How a surface looks. See [Materials and textures](materials-and-textures.md). |
| Animation clip | `.uanim` | Keyframed values over time, played by [Animation](animation.md) components. |
| Audio clip | `.wav`, `.ogg`, `.mp3`, `.flac`, `.aif`, `.aiff`, `.m4a` | A sound, played by [Audio Sources](audio.md); it can be converted to Ogg Vorbis and to mono on import. |
| Synth | `.usynth` | A sound made as it plays, played as an audio clip; scripts move its parameters. See [Synths](synths.md). |
| Texture | `.png`, `.jpg`, `.jpeg`, `.tga`, `.bmp`, `.gif`, `.webp`, `.tif`, `.tiff`, `.qoi`, `.dds`, `.hdr`, `.exr`, `.psd`, `.psb`, `.svg` | An image. `.hdr` (Radiance) and `.exr` (OpenEXR) are high dynamic range, for HDRI skies: their values are kept as half floats. A `.dds` file is read as an image (any of its formats, compressed or not; of a cube map or array, the first face), floating-point ones as HDR, and compressed again for builds as its settings say. A Photoshop file (`.psd`, `.psb`) is read as its merged image, all its layers as they show, with its transparency: saved again, it's imported again. Photoshop writes that image when *Maximize Compatibility* is on (Preferences > File Handling; on unless changed); a file saved without it can't be read until it's saved again with it. RGB, grayscale, bitmap, indexed and CMYK documents work, at 8, 16 or 32 bits (32-bit ones are high dynamic range). An `.svg` is drawn at 1024 pixels on its longer side as a texture (then as *Max Size* allows); [UI images](ui.md#ui-image) draw it again at the size they take on screen, so it's sharp at any. Text in an SVG isn't drawn: turn it into paths in the drawing tool. A `.tga` may be colour-mapped (a palette and each pixel's index into it, raw or run-length encoded), as character and vehicle packs often save their albedos. A `.tif` with a fourth channel whose meaning it leaves unspecified (as image editors often save RGBA) has it read as its alpha. |
| Data file | `.json`, `.csv`, `.txt` | Data scripts read: levels, dialogue, tables of stats. See [Data files](../scripting/data.md). |
| Font | `.ttf`, `.otf`, `.ufont` | Letters for the game's interface and 3D text; a `.ufont` is a [font family](ui.md#font-families) (faces and fallbacks). See [Game UI](ui.md#ui-text). |
| Text style sheet | `.utextstyle` | Named styles, fonts and sprites for rich text. See [Game UI](ui.md#text-style-sheets). |
| Model | `.gltf`, `.glb`, `.fbx`, `.obj`, `.blend` | Meshes, their materials and textures; skeletons and animations (see [Skeletal animation](animation.md#skeletal-animation)). |
| Render texture | `.urt` | An image a camera draws into. See [Cameras](cameras-and-post-processing.md). |
| Reflection probe | `.uprobe` | A baked reflection, made by *Bake Reflection Probes*. |
| Input actions | `.uinput` | The game's actions and their bindings. |
| Graphics settings | `.ugraphics` | The game's graphics quality. |
| Physics settings | `.uphysics` | Gravity, the fixed step, which layers collide. |
| Post-processing profile | `.upost` | How a camera's image is finished. |

Create new assets from the Project panel: right-click a folder, **Create**.

Right-click an asset (or a folder) and **Find References** to see what uses it: other assets
naming it (scenes, prefabs, materials, profiles, settings, animators, clips, synths, text
styles, fonts, terrains' layers, models whose import puts a material in place; scripts naming
a data file by its path or another script by its name), entities of the open scene, saved or
not, and its lighting (its sky). Click one to show it.
Deleting something that's in use asks first, listing what would lose it; deleted assets go to
the system's trash, with their `.meta`.

## Models

Dragging a model or a prefab over the Scene view shows where it will land: on the surface under
the pointer, standing on it (turned to its slope, onto a wall or a ramp), or on the ground
where there's nothing. Dropping a model into the Scene view (or double-clicking it) places it in the scene: an
entity for each node, with the model's meshes and its own materials (`Model › Mesh`). glTF
models keep their PBR materials as they are; FBX and OBJ materials are converted to the
[Standard material](materials-and-textures.md). Tangents for normal maps are computed on
import, as modelling tools bake them.

A placed model is an **instance** of it, as a [prefab's](scenes-and-entities.md#prefabs) is:
when its file (or its import settings) changes, what the model has new comes in, what it no
longer has goes, and what the scene changed in it stays: a part switched off, a component
added or removed, a field set. Its nodes are matched by their names, so they can be moved round
in the file. Nothing goes the other way: an instance can't change the model (there's no
*Apply* or *Open* for it); *Unpack Completely* makes it plain entities that no longer follow.

**`.blend` files** are imported through Blender, when it's installed: the editor finds it on
the `PATH` or where its installer put it (or set it in *Preferences > External Tools*). Blender
exports the file in the background as glTF, with its modifiers applied and its lights and
cameras, and that is imported. It takes a few seconds, once: the result is kept in `Library/`
until the file changes. Without Blender, export the model as glTF or FBX from it instead.

What else comes in:

- **Vertex colours** (glTF and FBX) multiply the Standard material's base colour; a project
  shader reads them as `in.color`. A **second set of texture coordinates** is `in.uv1`.
- From glTF materials: **unlit** ones (`KHR_materials_unlit`) use the Unlit shader, the
  **emission strength** (`KHR_materials_emissive_strength`) is kept, and the base colour
  texture's **transform** (`KHR_texture_transform`, its scale and offset; not its rotation)
  becomes the material's tiling and offset. **Clearcoat**, **sheen**, **anisotropy**,
  **transmission** with its **volume**, **IOR** and **specular** (`KHR_materials_clearcoat`
  and the others) turn on Standard's [layers](materials-and-textures.md#layers-clearcoat-sheen-anisotropy-transmission-specular).
- glTF **lights** (`KHR_lights_punctual`) and **cameras** become Light and Camera components
  on their entities when the model is placed. Light intensities are taken as Blender exports
  them (divided by 683 lm/W), so a scene looks as it did there. A light without a range gets
  one where it's down to 1 %. FBX lights (point, spot, directional) and cameras come in the
  same way, an FBX light's intensity of 100 % being a Light's 1.
- glTF textures keep their **sampler**: pixel art sampled *Nearest* stays sharp (Point
  filter), and clamped or mirrored wrapping stays as the file says.
- Compressed and quantized glTF files open: **meshopt** compression (`EXT_meshopt_compression`,
  as gltfpack writes) and 16- and 8-bit attributes (`KHR_mesh_quantization`). Triangle strips
  and fans become triangles; points and lines are left out, and the Console says so.
- An image a glTF can't read (missing, or in a format nothing reads) doesn't stop the model:
  it's white in its place, and the Console names it.
- FBX materials bring their **metal** and **roughness** (values and maps, packed into a mask
  map with the occlusion map), their **emission** map, their **opacity** (see-through below
  1), and whether they're **two-sided** or **unlit**. Blender's FBX files are read as Blender
  writes them (its metallic as the reflection factor).
- An FBX or OBJ texture that isn't where the file says, nor beside the model, is looked for
  anywhere under `Assets/` by its file name (whatever the case), then by its name with any
  image extension (a model naming `Rock.psd` takes `Rock.png`): textures kept in a folder of
  their own are found.

Selecting a model in the Project panel shows its **import settings** in the Inspector, kept
in its `.meta`, with what it holds (meshes, nodes, textures, vertices, triangles, size):

| Setting | What it does |
|---|---|
| **Scale Factor** | Multiplies the model's size once it's in meters: its meshes and its nodes' positions. For files made at another scale. |
| **Normals** | *Import*: as the file has them (calculated smooth where it has none). *Calculate Smooth*: smooth across shared vertices. *Calculate Flat*: one normal per triangle, faceted. |
| **Forward** | Which way the model looks in its file: *+Z* (as many characters are exported), *+X* or *-X* turn it to look along -Z, the engine's forward, so it's placed facing the way its entity looks. Its animation turns with it. |
| **Root At Origin** | Its top parts (and their animation) moved to the model's origin: a kit's piece saved away from it sits where it's placed, not that far off. |
| **Bake Scale** | The scales of its parts go into their meshes (and their children's positions), the parts left at 1: each mesh is its real size on its own, for a part used apart from the model (an FBX from Blender scales its parts by 100). Not for skinned or animated models. |
| **Import Materials** | The model's own materials and textures; off, its meshes use the default material (assign your own in their Mesh Renderers). |
| **Materials** | Each of the file's materials, by name, and what's used for it: *From the file*, or a material of the project in its place (pick it, or drop one from the Project panel). For files whose materials lack their textures (an FBX whose image wasn't linked when it was exported), or to share one material across models. Every mesh with that material, wherever the model is placed, and in builds, takes the project's. |
| **Parts** | Each node with meshes: untick one and it's placed switched off. For kits that carry every variant at once (a character holding all its weapons, a car with every bumper). |
| **Clips** | Parts of an animation as clips of their own: a name, the animation, from and to (seconds). Added after the file's own animations, which keep their numbers (`#a0`, `#a1`…). |

Changes wait for **Apply** (or **Revert**), and the model is imported again. What's placed
from the model follows: its instances take the new meshes, parts and animations, keeping what
the scene changed in them and their own place.

## Thumbnails

The Project panel shows images as thumbnails, materials as a sphere drawn with them, and
models and prefabs rendered from the upper front. They're drawn when first shown (a few at a
time) and again when the asset changes.

## Previews

Selecting an asset in the Project panel shows a **Preview** at the bottom of the Inspector
(click its header to fold it):

| Asset | Preview |
|---|---|
| Model, prefab | Drawn as the game would draw it, lit by a sun. Drag to turn it, scroll to zoom. |
| Material | On a sphere, turned and zoomed the same way. |
| Texture | The image over a checkerboard (for transparency). |
| Audio clip | Its waveform, length and sample rate; **Play** plays it on its own, with a playhead. |
| Script | Its first lines. |

## Textures

Selecting a texture in the Project panel shows its **import settings** in the Inspector:
whether it holds colours, a normal map or other data, its largest size, filtering, wrapping
and mipmaps. They are kept in its `.meta`. See
[Texture import settings](materials-and-textures.md#texture-import-settings).

## Importing

Models and images are **imported** before they're drawn: read from their file, turned into
meshes and pixels. Two things keep that from slowing the editor down in a large project:

- **The import cache.** What importing produces is kept in `Library/Imported/`, one file per
  asset. Opening the project again reads it from there instead of importing again; an asset
  whose file changed (its size or modification time) or that a newer Umbara imports
  differently is imported again. The cache belongs to each machine (it isn't committed) and
  can be deleted at any time: it fills again as assets are used. Builds use it too.
- **Importing in the background.** The editor imports models and images on other threads,
  several at once. A scene opens at once and its objects appear as their assets arrive; the
  status bar shows **Importing assets** with how many are done, and **Cancel** stops those
  that haven't started (they stay missing until their file changes). Baking reflection
  probes waits for imports to finish.

## Building

**File > Build Settings** names the game, its first scene, its window and its icon, and
exports it for a platform. A build is the player program plus one **pak** file holding only
the assets the game uses: its scenes and what they refer to, through and through. Its scenes
are the ones in **Scenes In Build** (and the one it starts in); with none listed, every scene
of the project. A scene left out, and what only it uses, isn't in the game, so `Scene.load`
can't go to it. A script brings in the modules it `require`s and the scripts it adds by name:
any whose name it writes as a string, as in `add_component("Inventory")`.

- scenes and prefabs as they are;
- scripts compiled to Luau bytecode;
- models converted to a form that loads without parsing: each vertex stream and the
  triangles packed by meshoptimizer's codecs (lossless, about a fifth smaller once
  compressed), their images block-compressed for the GPU too (BC1 or BC3 for colour, BC5 for
  normal maps, at most 4096 on a side);
- textures block-compressed for the GPU (BC1, BC3, BC5, BC7, BC6H for HDR) with their mipmaps;
- the project's graphics and physics settings (the assets Project Settings names), input
  actions and layer names, and the post-processing profiles in use.

With **Splash Screen** on (as it starts), a built game opens on the engine's splash while
its first scene loads behind it: on black, with a soft sound, the crescent of the engine's
icon comes slowly closer out of the dark, stops a moment, then rushes in past the screen's
edges; then "MADE WITH UMBARA" fades in and out (about six seconds in all). The scene is read
and what it draws with loaded meanwhile, on other threads, several files at once (the splash
doesn't stutter while a big model or texture loads); if it takes longer, the text stays until it's ready. Then the
game begins, its first scene (interface included) coming in from black over a quarter of a
second. The window shows once its first frame is drawn, never blank.

A build runs beside the editor, which stays usable: the Build Settings window shows how many
assets are cooked so far and can cancel it. Assets are cooked on every core, and what a build
compressed (textures, models' images) is kept in `Library/` and reused while neither the file
nor its settings change, so the next build is much quicker.

The game reads the pak as it goes: opening it reads only its index, and each asset is read
(and uncompressed) when a scene first needs it, so memory holds what's loaded, not the whole
game. A scene's first frame readies the GPU for everything in it at once (its shaders'
pipelines compiled on every core), so nothing stalls later as things come into view.

Each asset in the pak, and its index, carries a checksum (CRC-32) that the game checks as it
reads them. A pak damaged anywhere (a broken download, a failing disk, a byte changed by
hand) isn't opened, or the damaged asset fails to load with an error naming it ("… is damaged
in the pak; build the game again"), instead of a crash or a wrong picture later. It catches
damage, not someone who means it: it doesn't hide or lock the game's assets.

After a build the Console shows what the pak holds: its total size (and before
compression), each kind of asset's share (textures, models, audio, scenes…) and the ten
largest assets, so it's clear what to shrink when a build grows.

### Web

The **Web** platform builds a game that runs in a browser with WebGPU (Chrome and Edge, Safari
26, Firefox 141 on Windows, and newer): a folder with `index.html`, the player as WebAssembly
(`umbara_player_bg.wasm` and the scripts that load it) and `game.upak`. Put the folder on any
web server (itch.io, GitHub Pages, your own) and open its page. Browsers don't run it from
files on disk: **Build And Run** serves the folder on this computer
(`http://127.0.0.1:<port>/`) and opens the browser.

It's the same game and the same renderer: scripts, physics, sound, the interface and the
graphics settings. What changes in the browser:

- the page's canvas fills the window; the pointer is locked when the player clicks (the
  browser asks for that), and freed with Esc;
- sound starts with the player's first click or key (browsers keep pages silent until then);
- saved games go to the browser's storage for the site, written every few seconds and when
  the page is left, as well as by `Save.write()`;
- occlusion culling is off (wgpu 30 doesn't hand WebGPU its query set);
- textures stay block-compressed (BC), which desktop GPUs read; phones' GPUs don't;
- the player downloads about 7 MB (compressed by the server) before the game's own pak.

#### The game's own page

The build's `index.html` is a plain page with the game's canvas filling it. A project can
bring its own: whatever is in the project's **`Web/`** folder (beside `Assets/`) is copied
over the player's files, folders and all, and its `.html` files have `{{NAME}}` replaced with
the game's name. A page of its own keeps what starts the game:

```html
<canvas id="umbara" tabindex="0"></canvas>
<script type="importmap">{ "imports": { "wasi_snapshot_preview1": "./wasi.js" } }</script>
<script type="module" src="./umbara.js"></script>
```

and may have `<p id="umbara-loading">` (taken away once the game starts) and
`<pre id="umbara-error">` (shown if it can't). Its own scripts talk to the game through
`umbara`: see [The web page](../scripting/page.md).

```html
<button id="pause">Pause</button>
<script type="module">
  import { umbara } from "./umbara.js";
  document.getElementById("pause").onclick = () => umbara.send("pause", { why: "button" });
  umbara.on("finished", (data) => alert(`Your time: ${data.time}`));
  umbara.handle("player", () => ({ name: "Ana" }));
</script>
```

The web player is built with `scripts/build-web.ps1` (see the README).
