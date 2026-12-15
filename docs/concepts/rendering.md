# Rendering

## How a frame is drawn

Umbara draws with a **Forward+** (clustered forward) renderer in **HDR**. For each camera:

1. **Culling**: meshes outside the camera's view, on layers its culling mask leaves out or
   hidden by their LOD group are skipped. What remains is sorted and grouped so that copies
   of the same mesh with the same material are drawn together in one call (instancing).
   Before that, what the camera can't show at all is left out of its frame: what's neither
   in its view nor casting a shadow it may show (into the sun's cascades, from anywhere
   between them and the sun, or within reach of a light with shadows). A scene of thousands
   of trees costs the CPU only those near the camera. Everything is kept when something draws
   or traces the scene from elsewhere: a planar reflection, realtime GI or light probes,
   reflections traced through the scene, and the frame a realtime reflection probe captures.
2. **Light clusters**: the view is cut into a 16 × 9 × 24 grid of cells; a compute pass lists
   the lights reaching each cell. A pixel then only looks at its cell's lights, so a scene can
   have many point and spot lights without every pixel paying for all of them.
3. **Shadow maps** for the lights that cast shadows (see [Lighting](lighting.md)).
4. **Depth prepass**: depth, normals and motion of everything opaque. Ambient occlusion and
   screen-space reflections read them, and opaque pixels are then shaded only once.
5. **Ambient occlusion** (GTAO or CORTAO), if on.
6. **Opaque pass**: every opaque surface lit, in linear HDR colour.
7. **Global illumination** (screen-space), then **screen-space reflections**, if on.
8. **Sky**, then **transparent** surfaces back to front.
9. **Temporal resolve**: DittoSR (which also upscales) or TAA, when chosen.
10. **Post-processing**: bloom, exposure, colour grading, tonemapping, vignette, then FXAA or
    SMAA. See [Cameras and post-processing](cameras-and-post-processing.md).

Working in HDR means light can be brighter than white: a lamp, the sun on metal, the sky. The
tonemapper decides at the end how that range fits the screen.

### Debug views

The Scene view's shading menu (the sphere button on its toolbar, *Lit* by default, highlighted while it shows anything else) shows one part of what makes
each pixel instead, to see why something looks as it does:

| View | Shows |
|---|---|
| Albedo | The surfaces' colour, unlit. |
| Normals | Their normals (normal maps included), as colours: x red, y green, z blue. |
| Lighting Only | The light alone, on grey surfaces that don't shine or glow. |
| Ambient Occlusion | The material's occlusion and the screen's ambient occlusion, together. |
| Roughness | White where surfaces are rough, black where they're smooth. |
| Metallic | White where they're metal. |
| Wireframe | Every triangle's edges, hidden ones too, over black. |
| Path Traced | The scene path traced: from each pixel a path bounces round it (up to five surfaces), each surface lit by every light through a shadow ray, the sky where it leaves; one more path a pixel each frame, averaged while nothing changes (it starts again when the view, the scene or a light does). A reference for what the real-time image approximates: surfaces count by their colour and glow (not textures' detail; a project shader's, by its main colour and texture), and what's transparent or skinned isn't in it. What's cut out (leaves, grass cards) is met only where its picture shows (its outline kept 512 cells a side), and impostors are left out (their cards turn to whoever looks). A scene whose triangles are too many for the GPU's buffers isn't traced: the view shows it lit. Shown through the camera's post-processing. |
| Overdraw | How many surfaces each pixel draws, one over another, added up: the brighter, the more the GPU draws what's then hidden (or blended over). |

They're shown as they are (but Path Traced): no post-processing, bloom or reflections over them. The Game view
always draws the game as it looks.

## Graphics settings

The game's quality is a **graphics settings asset** (`Assets/Settings/Graphics.ugraphics` in a
new project), edited in **Edit > Project Settings > Graphics**, which also chooses which one
the project uses, or in the Inspector when selected, in sections: **Resolution**, **Shadows**,
**Lighting** (Ray Tracing among them), **Rendering**, **Display** (HDR output) and
**Post-processing**. Built games
carry these settings, and scripts can change them while the game runs (an options menu, see
[`Graphics`](../scripting/graphics.md)).

| Setting | What it does |
|---|---|
| Render Scale | The share of the screen's resolution the 3D view is drawn at, from 0.25 to 1. Lower is faster; the upscaler brings it to the screen's size. |
| Upscaler | **Point**: square blocks, for a pixelated look. **Bilinear**: stretched smoothly, cheap, softer as the scale goes down. **DittoSR**: rebuilds detail from several frames; sharp even at half resolution. |
| DittoSR Sharpness | 0 soft, 0.6 as reconstructed, 1 sharpened. |
| Shadows | **Off**, **Low** (1024 px maps), **Medium** (2048) or **High** (4096). |
| Shadow Distance | How far from the camera directional shadows reach, in meters. Shorter is sharper. |
| Shadow Cascades | How many maps the sun's shadows are split into along the view, 1 to 4: each covers a stretch of the shadow distance, the close ones small and sharp, the far ones wide. More are sharper everywhere and cost a shadow pass each. |
| Cascade Split | Where the cascades split, from 0 to 1: **0** evenly along the distance, **1** each as many times further as the last (logarithmic: the closest very sharp, the farthest coarse). About 0.7 suits most views; lower it when far shadows look blocky. |
| Shadow Filtering | **Per Light**: each light's own *Shadows* (Hard, Soft or PCSS). **Hard**: every shadow sharp-edged, the cheapest, for low-end phones. **Soft**: every shadow evenly blurred (percentage-closer filtering). **PCSS**: every shadow contact-hardening, sharp where it touches its caster and softer the further it falls, sized by each light's *Light Size*. |
| Shadow Softness | How wide soft shadows' edges are, from 0.25 to 4 (1 as drawn by default). Above 1 their taps spread on a disc turned pixel by pixel, which anti-aliasing smooths. PCSS shadows are never sharper than it at contact. |
| Ray Traced Shadows | With **Ray Tracing** on, on a GPU with ray-tracing hardware: the sun's shadows are traced through the scene instead of drawn into its cascades. From every pixel a ray goes towards a point of the sun's disc (picked by blue noise, a different one each frame); the frames are added up and blurred as wide as each pixel's penumbra, so shadows are sharp where they touch their caster and softer away from it, as wide as the light's *Light Size* (Hard shadows: sharp), and they reach as far as the view sees, past the Shadow Distance. What rays don't meet (skinned and transparent objects, shadow-only renderers) still casts into the cascades, which hold nothing else. A transparent surface takes the shadow of what's behind it. Without ray-tracing hardware, the cascades alone. |
| Texture Quality | The size textures are drawn at: **High** their full size (the default), **Medium** half as wide and high, **Low** a quarter, **Very Low** an eighth. Their largest levels are left out as they go to the GPU (a quarter, a sixteenth or a sixty-fourth of the memory), so it suits devices short of video memory; changed while the game runs, textures are uploaded again as they're next drawn. Textures without mipmaps (the interface's pictures, pixel art set so), lookup tables, HDR images, lightmaps and the sky keep their size; a compressed texture stops halving where its size would no longer be whole blocks of 4 pixels. |
| Reflection Probes | Shiny surfaces reflect baked probes. |
| VSync | Frames wait for the screen's refresh: no tearing, but never more frames a second than it refreshes. Off (the default), the game draws as fast as it can. In the editor's Play mode, off lets the Game view run as fast as it can; on, the editor keeps to its **Frame Rate Limit** (Preferences > Scene), as it does while editing. |
| Frame Generation | **Off**, **2x**, **3x**, **4x** or **Auto**: images made between each two frames drawn, shown before the later one: two to four times the frames on screen, each a frame later (see [frame generation](#frame-generation)). Off by default. |
| HDR Output | **Off**, **On** or **Auto**: built games show highlights brighter than white on displays that can (see [HDR output](#hdr-output)). **On** wherever the window can show HDR, **Auto** only when the display says it's in HDR. Where it can't be had, SDR as before. Off by default; the editor stays SDR. |
| Paper White | HDR output: how bright white is, in nits (10 to 10,000; 200 by default): the interface, and the scene below its highlights. About 200 for a room, more in daylight. |
| Peak Brightness | HDR output: how bright the brightest highlights get, in nits; never past what the display says it can. 0 (the default): the display's own (1000 where it doesn't say). |
| Occlusion Culling | Objects hidden behind others aren't drawn: after the depth prepass, the depth is brought down into a pyramid of ever smaller images (each texel the farthest depth under it, Hi-Z) and every object's box is tested against it at once on the GPU, however many there are; those hidden are left out of the next frames until a part of their box shows. Results come a frame or two late, so something appearing from behind a wall can show a frame late; turn it off if that's noticeable. Spot and point lights' shadows are also kept from frame to frame while nothing in them moves. |
| Order Independent Transparency | Transparent surfaces blend whatever order they're drawn in: each one's colour weighted by its opacity and nearness, added up, laid over the scene in one pass. Right where they cross or pile up (foliage cards, smoke, glass behind glass), and nothing pops as the sorting changes; a little less exact than sorting where surfaces are apart. Additive ones are drawn as before. Off (the default), they're sorted far to near, object by object. |
| Post Profile | The [post-processing profile](cameras-and-post-processing.md#post-processing) under every volume: what cameras show where no volume reaches. |
| Subsurface Scattering | Materials with [Subsurface](materials-and-textures.md#subsurface) have their diffuse light spread across the screen as far as it goes under them: skin's shadows soften and warm as they should. Two passes over the screen, only while such a material is in view, and not with MSAA (there, and off, their light wraps round instead). On by default. |
| Ray Tracing | Effects that can trace rays through the scene do so where they ask: [reflections](cameras-and-post-processing.md#reflections) set to **Ray Traced**. What rays meet is the scene's static and moving meshes (not skinned or transparent ones). Where the GPU has ray-tracing hardware (and its driver ray queries: Vulkan, DirectX 12, Metal), it traces them: each mesh is built into a structure of its own on the GPU the first time it's drawn (a deformed one, cloth or morphed, each time it changes), and the objects into one over those, made again every frame something moves, so rays meet things where they are now, with nothing built on the CPU; the same image many times faster (a big hall's ray-traced reflections: 22 ms a frame by compute shaders, 2 ms by the hardware). Elsewhere, and in the browser, compute shaders walk a hierarchy of the scene's triangles, built on another thread and rebuilt as things change, at most every two seconds (`UMBARA_RAY_QUERY=0` asks for those everywhere, to compare). Off (the default), those effects use their screen-space methods. |
| Light Layers | Lights light only the renderers on their layers (see [light layers](lighting.md#light-layers)); **Light Layer Names** names the 8. Off (the default), every light lights everything and the layers are hidden. |

Ambient occlusion, screen-space reflections and bloom are effects of
[post-processing profiles](cameras-and-post-processing.md#effects), so volumes can change them
from place to place. Anti-aliasing is each camera's (its *Anti Aliasing*).

## Render scale and upscaling

Drawing fewer pixels is the single biggest saving on weaker GPUs and phones. With a render
scale of 0.5 the 3D view is drawn at a quarter of the pixels, then brought up to the screen:

- **Bilinear** stretches the image. It costs almost nothing but the picture gets soft.
- **DittoSR** is a temporal upscaler: each frame is drawn with a sub-pixel offset (jitter),
  and DittoSR combines the new frame with what it built from the previous ones, following
  the scene's motion. Detail at the full resolution builds up over a few frames; where
  something is revealed or changes, it takes more of the new frame so nothing trails behind.
  It works in a perceptual encoding of HDR colour, keeps thin features (wires, far rails,
  foliage) steady, also while the view moves, and has its own sharpening. To see it at work,
  [`umbara-cli frames`](../command-line.md#frames) records a few seconds and measures how much
  they shimmer.
- **Point** makes each pixel a square block, unblurred: the pixelated look of pixel art games.
  Pair it with a low render scale (0.25 makes 4 × 4 blocks), no anti-aliasing, and textures
  imported with the **Point** filter.

The editor's Scene view always draws at full resolution without temporal effects; the Game
view and built games use the project's settings.

## Frame generation

**Frame Generation** shows images made between each two frames the game draws:

- **2x**, one image between each two: a game drawing 30 frames a second shows 60, and one
  drawing 60 shows 120 where the screen refreshes that fast;
- **3x** and **4x**, two and three images, evenly apart: 30 frames drawn a second show as 90
  or 120;
- **Auto** makes as many as bring the game up to the screen's refresh rate, none while it gets
  there itself: on a 60 Hz screen, a game drawing 40 frames a second gets 2x, one drawing 25
  gets 3x. It goes up after half a second slower, and down after a second and a half faster,
  so a moment's hitch doesn't change it.

Each image is made from the two frames around it and the motion the renderer wrote for the
later one, in compute passes taking a fifth of a millisecond for each image at 1920 × 1080 on
a desktop GPU (the motion field once for the frame, the rest for each image):

- the frame's motion field, and for each pixel the farthest motion around it (what's behind
  an edge) and the nearest and farthest distances;
- a splat: every pixel of the later frame moved back to where it was at the image's moment, the nearest
  kept where several land (so thin posts and wires aren't lost, however far they move from
  what's behind them), then the motion of what won each place;
- the image: each pixel the later frame where the splat put it, blended with the earlier
  frame where that point was, or the earlier frame alone where something moved off it
  (uncovered), following what's behind. Next to an edge, the frame where the sample's filter
  doesn't reach across it is taken alone, so outlines aren't dragged along.

The interface is drawn on every image, sharp. The images made wait for the frame after them,
so what's on screen is a frame later than without them: frame generation suits games at 30 to
60 frames a second more than fast competitive ones. The images wait for the screen's refresh,
as with VSync on, whatever VSync says: a game that could draw as fast as the screen refreshes
draws at half that with 2x, a third with 3x (Auto makes no images then). Lighting that changes
between frames (reflections, flashes) is blended, not followed. The further things move
between frames drawn, the harder it is: an image made between frames far apart (4x of a game
at 15 frames a second) is less exact than one between frames close together.
[`umbara-cli frames --fg`](../command-line.md#frames) measures 2x against frames drawn at the
same moments. The browser shows the frames drawn only.

In the editor's **Play**, the Game view does it too: the game moves on and is drawn on one
editor frame in two, three or four, and the images made are shown on the others, kept evenly
apart. It shows what frame generation looks like; how smooth it is is told best by a build, as
the editor's own work goes on between the frames it shows (the Game view's stats show how many
are drawn a second). Auto there aims for the editor's frame rate limit (**Edit > Preferences**,
60 when off), from the GPU's time for a frame.

## HDR output

With **HDR Output** on (Project Settings > Graphics > Display), the player draws for an HDR
display where the window can show one: highlights (the sun on metal, lamps, fire, the sky by
the sun) go past white, up to **Peak Brightness**, while the rest of the picture and the
interface stay at **Paper White**, as they'd look in SDR.

The picture is made as always (tonemapped, graded, anti-aliased, upscaled, frames generated
between, all in SDR), and each pixel also keeps how much brighter than that it should show:
nothing below the picture's highlights, and through them the scene's own brightness, rolled
off smoothly towards the peak. As the frame is shown, that's multiplied in, the interface
(drawn apart, at paper white) laid over it, and the result encoded as the window wants it:

| Where | What the window gets |
|---|---|
| Windows (DirectX 12, Vulkan) | scRGB: half floats, linear, 1 = 80 nits. Paper white and the peak in nits, the peak no higher than the display reports. Needs Windows' *Use HDR* on. |
| macOS, iOS (Metal) | Extended linear sRGB (EDR): 1 = the system's white, as bright as its headroom allows at the moment. |
| Linux (Vulkan), where the compositor offers it | scRGB, else HDR10 (PQ, BT.2020, 10 bits a channel). |
| The browser (WebGPU) | Extended sRGB on a canvas, where the browser and display support it (Chrome on an HDR display). |

Anywhere else (OpenGL, a display not in HDR, a window that offers no HDR format) the game
shows in SDR, without a word; scripts can tell with `Graphics.hdr_supported`. Screenshots and
render textures stay SDR, and the editor's Game view too.

## Anti-aliasing

Edges of triangles are drawn as stairs of pixels. Each camera's *Anti Aliasing* hides that
its way:

- **FXAA** looks for contrast in the finished image and blurs along edges. Very cheap.
- **SMAA** detects edges, works out the shape of each stair and blends exactly along it:
  sharper than FXAA, still cheap.
- **TAA** jitters each frame and blends it with the previous ones (reprojected with motion
  vectors), which also calms flickering on fine detail. It can blur fast motion a little,
  and leave a trail behind what moves across a busy background. The camera's *TAA History*
  (0.5 to 0.97, 0.9 by default) is how much of each frame the earlier ones make: less leaves
  shorter trails and flickers more. *TAA Clip* (0.5 to 2, 1.25 by default) is how far the
  earlier frames may stray from what's around each pixel now: less cuts trails and ghosts
  sooner, more keeps fine detail steadier. Against trails in a fast game (a racing car over
  the track) start at History 0.85 and Clip 0.75. What's behind everything (the sky, where
  nothing is drawn) moves as the camera turns, like the rest: what stands against it doesn't
  trail over it in a turn. Things that move without motion vectors (transparent ones,
  particles) still can.
- **MSAA** (the camera's *MSAA*, on its own or with one of the above) draws opaque objects
  and the sky with 2, 4 or 8 samples a pixel and averages them: edges come out exactly
  smooth and sharp. Being a forward renderer, Umbara can do it cheaply; screen-space effects
  (ambient occlusion, reflections, temporal passes) read a one-sample copy of depth (the
  nearest sample), normals and motion. Transparent objects are drawn after, one sample a
  pixel.

## Levels of detail

A **LOD Group** on an entity shows one of its children at a time: the first child (LOD 0)
close up, the next ones as the object takes less of the screen, and none below the *cull*
size. Its fields are the screen heights (from 0 to 1) at which LOD 1, 2 and 3 take over.

In the Inspector they're a bar: the levels side by side, from the object filling the screen
(left) to culled (right), each as wide as the share of the screen's height it's shown for.
Drag the borders between them; right-click a level to add one or remove it. A camera above
the bar marks how tall the Scene view's camera sees the object now (by its LOD 0's biggest
mesh, as the game measures it), so which level shows from there.

**Entity > Generate LODs** turns a selected mesh into an LOD group with three levels: the
mesh itself and two simplified versions (about half and a quarter of the triangles), made
with meshoptimizer when they're first needed. A mesh's open edges stay where they are (meshes
side by side stay joined), except in meshes made of many small open pieces, such as leaves
and grass cards, where keeping them would keep nearly everything. A level is a mesh
reference too: `GUID#m0@1` is a model's first mesh at level 1, in a Mesh Renderer or from
the command line.

### Impostors

Far away, a whole model (a tree, a building, a crowd of seats) can be one card that turns to
face the camera and shows the model as it was seen from that side: an **impostor**. Hundreds
of trees cost what hundreds of quads cost.

**Window > Impostor Generator** (or *Create Impostor…* on a model or prefab in the Project
panel) captures its *Source* (a model or prefab picked there or dragged in from the Project
panel, or an entity dragged in from the Hierarchy, with what's under it) from a grid of
directions, latitudes from straight below to straight above
by longitudes round it (one latitude: round the horizon only, and the card stays upright,
turning about the vertical; for what's only seen from the ground, each view sharper), into two atlases: its colours, unlit, and its normals. It shows how
many views that makes, how many pixels each gets and how much of the atlas they fill, and the
source inside a sphere of the directions, seen from a little above. **Generate** makes, beside
the source (an entity's: beside the scene). Made again, it goes beside the last one (`<Name>
Impostor 1`); with *Replace* on, over it, keeping its files' GUIDs, so what uses it shows the
new one:

- `<Name> Impostor.uprefab`: a LOD Group with the original as LOD 0 and the card as LOD 1;
  the card takes over below *Card below* of the screen's height, and both go below *Culled
  below*. Place it instead of the model.
- `<Name> Impostor/`: `Color.png` and `Normals.png` (imported without mipmaps, which would mix
  neighbouring views, and the normals as numbers) and `Impostor.umat`.

The card is the built-in `impostor` mesh, placed at the model's centre and scaled to its
size, with the built-in **Impostor** shader: lit like everything else (shadows received,
lights, fog), blending the four views nearest the camera's direction (*View smoothing*), its
normals as strong as *Normal strength*. Its shadow is the card turned to the light, showing
the view from it, set back along the light's rays so the card the camera sees isn't darkened
by it. Its material's brightness and saturation can be changed without capturing it again.

What's captured: the active Mesh Renderers (a LOD Group's first level only), with their
material's base colour and map, normal map and cutout. Effects a shader adds (wind,
animation) and emission aren't. The command line does the same:
`umbara-cli impostor <project> <model|prefab>` (see [the command line](../command-line.md)).

## Static batching

While the game plays, the meshes of the entities marked **Static** (*Batching*) are merged
when it starts: one mesh for each material, layer, way of taking shadows and decals, colour,
and cell of 64 meters (so what's out of view is still left out), drawn as one thing. The
batches are made again when one of their entities is switched off or changes its Mesh
Renderer. One that moves (or whose parent moves: a rig an animation plays) leaves its batch
then and is drawn alone from then on. In the editor's views, while editing, each is drawn as
it is.

Left out, and drawn alone: blended materials (they're sorted object by object), LOD Groups'
levels (chosen object by object), skinned meshes and blend shapes, renderers whose material
scripts change, and shaders of a project's own that move vertices or read the object's space.

It saves the most where there are many small objects sharing few materials: scenery kits,
fences, props. Objects with materials of their own merge with nothing.

## Occlusion culling

Baked, it leaves out what can't be seen from where the camera is before the frame is even
put together: the CPU's work drops with what's hidden, not only the GPU's. (The *Occlusion
Culling* graphics setting above is something else: the GPU testing boxes every frame, with
nothing baked.)

1. Mark what never moves **Static**: *Occluder* for what hides what's behind it (buildings,
   walls, terrain: opaque, solid things), *Occludee* for what can be hidden (almost
   everything static). See [Static](scenes-and-entities.md#static).
2. Add **Occlusion Areas** (*Entity > Volume > Occlusion Area*) where cameras go: a box each.
   Without any, the space round everything static is baked, high up too, which takes longer
   and makes a bigger file.
3. **Window > Occlusion Culling** (a tab beside the Inspector's): *Bake*. The space in the areas is cut into cells (*Cell
   size*, 8 meters); from each cell's corners the occluders are drawn looking every way, at
   *Resolution* pixels a side, and what can be seen past them noted. The bake goes in
   `<Scene> Occlusion.uocc`, beside the scene, and the scene points at it.

While the game plays, each camera finds its cell and leaves out the occludees that can't be
seen from it (each its own, or a static batch whose every member can't). One that casts
shadows still casts them, as its shadow may fall where the camera sees. A camera outside the
baked cells, or with *Occlusion Culling* off, culls nothing. Bake again after the scene
changes: what's moved, or new, isn't known. *Visualize in the Scene view* (on while the tab is open)
shows what a camera where the Scene view is would leave out; with a camera selected, what that
camera would (its cell's culling and its frustum), so the Scene view shows only what it draws, and the tab counts the objects it leaves out from
there.

What helps: buildings, walls, hills, tunnels and rooms hiding much of the rest. In open spaces
(a park, a race track seen from above it) little is ever hidden; LOD Groups' culling and
impostors do more there. Leaves, fences and glass (cutout and blended materials) hide
nothing; neither do LOD Groups' members. Occluders thinner than a pixel at *Resolution* (far
away) can't hide things, and from a cell's insides more may be seen than from its corners.

## For phones

The renderer was planned to stay light on mobile GPUs:

- The Standard material reads at most four textures (metallic, occlusion and smoothness share
  one), and has no parallax or detail maps.
- Image-based lighting uses an analytic approximation instead of a lookup texture.
- A lower render scale with DittoSR keeps the image sharp for a fraction of the pixels.
- Shadows can be hard, ambient occlusion and reflections turned off, and bloom skipped, all
  from the graphics settings (or from scripts, per device).
