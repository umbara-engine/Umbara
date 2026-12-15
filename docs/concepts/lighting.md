# Lighting

## Lights

Add a light from **Entity > Light**. Every light has a **colour** and an **intensity**
(how bright it is), and a kind. At intensity 1, a white matte surface facing the light shows
the light's colour (a point or spot light at 1 meter); the sky's ambient light adds to it:

| Kind | Shines | Used for |
|---|---|---|
| Directional | Along the entity's forward, everywhere, from infinitely far | The sun or the moon. The first directional light also sets the procedural sky's sun. |
| Point | All around the entity, fading out at its **Range** | Lamps, fires, glowing things. |
| Spot | A cone along the entity's forward, out to its **Range** | Torches, headlights, stage lights. **Spot Angle** is the cone's full angle; **Inner Spot Angle** where it starts to fade. |

Light fades with distance as it does in reality (inverse square), smoothly reaching zero at
the range so lights don't end abruptly.

An **Area** light (**Entity > Light > Area Light**) is a rectangle, its **Area Size** wide
(along the entity's right) and tall (its up), shining from its front (the entity's forward)
out to its **Range**: soft light, and long, soft highlights on shiny surfaces, as from a
window, a screen, a softbox or a strip lamp. Its intensity is its brightness: a white
surface it fills the view of shows its colour. The diffuse light comes from the rectangle's
exact shape; highlights from the point on it each reflection meets, widened as a light that
big would make them. Its shadows (off when it's made: **Shadows** turns them on) are drawn
from its middle, as wide as what it faces within 70 degrees; with **PCSS** they soften as
its rectangle is big (its **Light Size** isn't used), sharp where things touch.

Two more area lights take their size from **Area Size** too (choose them in the light's
**Kind**):

| Kind | Its shape | Used for |
|---|---|---|
| Disc | An ellipse as wide and tall as its Area Size (a circle when they're equal), shining from its front as a rectangle does, as bright for its area | Round softboxes, ceiling lights, a lamp's diffuser. Its highlights are round. |
| Tube | A tube along the entity's right, its Area Size's width long and its height thick, shining all round out to its **Range** (from its middle) | Fluorescent tubes, neons, strip lights. Its intensity counts as a point light's, spread evenly along it: a short tube lights as a point light, a long one as a line of them. |

A disc's shadows are drawn as a rectangle's; a tube's as a point light's (six views), softened
by its length with **PCSS**.

Two more shape a beam, hard-edged:

| Kind | Its beam | Used for |
|---|---|---|
| Pyramid | A spot light's whose cross-section is a rectangle: its **Spot Angle** up and down, as much wider across as its Area Size's width is to its height | A projector, light through a doorway or a window frame. |
| Box | A box its Area Size wide and high and its **Range** deep in front of it; inside, light along its forward as a directional light's: its intensity counts as one's, and it doesn't fade with distance | Sunlight through one window, a rim or back light kept to one character, a moon lighting one part of a garden. |

A pyramid's shadows are drawn as a spot light's; a box's straight along it (as the sun's,
evenly blurred with **PCSS**).

The **Lighting** tab (*Window > Lighting*) counts the scene's enabled lights of each kind,
those casting shadows (a point or tube light's cost six shadow views, a spot, rectangle or
disc light's one)
and the reflection probes, baked, realtime or not baked yet.

### Cookies

A light's **Cookie** is a picture it shines through; its colours tint the light and black
stops it. Each kind uses it its own way:

| Kind | The cookie |
|---|---|
| Spot, Pyramid | Projected across the beam, like a slide: the picture's square fills the cone (its edges at the Spot Angle) or the pyramid. |
| Rectangle, Disc | The light's own face: it glows as the picture does (a window's panes, a softbox's round glow). Close up its pattern shows; further off the light reaching a point comes from more of it, so the picture blurs towards its average; highlights show it as sharp as the surface is smooth. |
| Box | Over its face, along its whole depth. |
| Directional | Repeated across the world every **Cookie Size** meters (clouds' shadows, leaves). |
| Point, Tube | None. |

Up to 16 different cookies show at once (each kept at 256 × 256 with its mips). Cookies
light surfaces as they're drawn; fog, baked lightmaps and traced light (path tracing, realtime
global illumination's rays) take the light without them.

### Light layers

Light layers keep a light to the things it's for: a character's rim light that shouldn't
touch the set, a lamp that lights the shop window and not the street. They're off in a new
project (every light lights everything): switch on **Light Layers** in *Project Settings >
Graphics*, and name the 8 layers there. Then each Light and Mesh Renderer shows its **Light
Layers**, both on *Default* to begin with: a light lights only the renderers on one of its
layers, and only they cast its shadows.

They choose direct light only: realtime global illumination, light probes and lightmaps carry
every light's bounce to everything. Off, they cost nothing; on, a light's check is a bit test
per light and pixel. Scripts read and set them as numbers, a bit each (`1` the first layer,
`2` the second, `3` both).

## Shadows

Each light chooses its **Shadows**:

| Type | Looks | Cost |
|---|---|---|
| None | No shadows. | Free. |
| Hard | Sharp edges. | The cheapest. |
| **Soft** (the default) | Evenly blurred edges. | A little more. |
| PCSS | *Contact-hardening*: sharp where the shadow touches what casts it, softer further away, as real shadows are. **Light Size** sets how soft (an angle in degrees for directional lights, 1.5 by default; a radius in meters for the others). Never sharper than Soft, even at contact. | The most. |

How they're made:

- **Directional lights** use **cascaded shadow maps**: the view is split by distance into up
  to four slices, each with its own shadow map, so shadows near the camera are sharp and far
  ones still exist. *Shadow Distance* (graphics settings) is how far they reach.
- **Spot** and **area lights** get one tile of a shared shadow atlas, **point lights** six
  (one per direction).
- **Shadow Bias** and **Normal Bias** push the shadow away from the surface to prevent *acne*
  (dark stripes on lit faces). Too much makes shadows float off their casters (*peter
  panning*). **Shadow Strength** lightens shadows (1 is fully dark).
- **Contact Shadows** (a light with shadows: directional, point, spot or area) add the small
  shadows its shadow maps are too coarse for, where things touch the ground and in small
  details and folds: from each pixel, a short ray is traced towards the light over the
  screen's depth, and only that light is darkened. **Contact Shadow Length** is how far (0.4 m
  by default: longer finds more, and wrongly more often); a point or spot light's are traced
  only within its range. Up to four lights in view have them, directional ones first, then
  the nearest to the camera (the rest go without). They only see what's on screen, so they
  fade at its edges, and work best as a complement to the shadow maps. Each light adds a ray
  per pixel: the Profiler shows their cost as *Contact Shadows*.

The graphics settings' *Shadows* quality sets the shadow maps' size and the number of
cascades, and *Soft Shadows* off turns every shadow hard.

## The environment

**Window > Lighting** opens a tab beside the Inspector with the scene's lighting settings (its
close button takes it away again), showing only those that apply: the sky's own for the sky
picked, the fog's while there's fog. Its changes are part of the scene: Undo and Redo take them
back and forth, and they're saved with it.

### Sky

| Mode | What fills the background |
|---|---|
| Procedural (the default) | A sky computed from the sun (the first directional light): blue above, a bright horizon, the sun's disc, warm at dusk. *Sky Tint*, *Ground Color*, *Atmosphere* (how much air the light crosses, 1 is Earth's) and *Sun Size* shape it. |
| Physical | The air as light crosses it, worked out from the sun (the first directional light): blue by day, paler at the horizon, orange and red at sunset, dark at night. *Atmosphere* (how much air, 1 is Earth's), *Haze* (dust and water in it: a paler sky and a glow round the sun), *Ground Color* and *Sun Size* shape it; it can have [clouds](#clouds). |
| Gradient | Three colours: top, horizon and bottom. |
| HDRI | A panoramic image (equirectangular), turned by *HDRI Rotation* and brightened by *HDRI Exposure* (stops). Use a high dynamic range image (`.hdr` or `.exr`): it keeps the sun and the sky as bright as they really are, so the light and reflections it gives are right; an ordinary image (PNG, JPEG) works too, but nothing in it is brighter than white. |
| Color | One colour. |

Under the **Physical** sky the sun's own light changes with it too: the first directional
light's colour is what gets through the air, white at noon, golden low down and red as it sets,
gone below the horizon. Turn the light to set the time of day; its colour and intensity are
the sun's at noon (a white light: white sunlight overhead).

### Clouds

The Physical sky can have a layer of **volumetric clouds** (*Clouds* on): heaps of cloud
worked out in 3D, lit by the sun through them (silver edges against it, dark bellies, gold at
sunset) and by the sky, fading into the haze far off.

| Setting | What it does |
|---|---|
| Cloud Coverage | How much of the sky they cover: 0.2 a few fair-weather clouds, 0.5 broken cloud, 1 overcast. |
| Cloud Density | How thick they are: 1 cumulus, less for thin, see-through cloud, more for dark storm cloud. |
| Cloud Height, Cloud Thickness | Their base's height and the layer's thickness, in meters (1500 and 1500: cumulus). |
| Cloud Wind Speed, Cloud Wind Direction | The wind that carries them: meters a second, and degrees round from +Z towards +X. |
| Cloud Shadows | How dark their shadows on the ground (0: none). |

Their shadows sweep across the ground with them: they shade through the sun's light (its
[cookie](#cookies), when it has none of its own), so whatever the sun lights is in them,
its shadows included. A storm rolling in is a script changing these as the game runs
([Lighting](../scripting/graphics.md#the-scenes-lighting)).

The clouds are drawn at half the screen's resolution, 64 steps through the layer per pixel,
and only while they're on: a clear Physical sky costs next to nothing.

### Ambient light and reflections

The sky also lights the scene from all around. Umbara captures it into a cubemap and filters
it twice: once into **irradiance** (the soft light every surface gets from the whole sky, kept
as nine spherical harmonics) and
once into **prefiltered reflections**, one level per roughness, so a rough surface reflects a
blurred sky and a smooth one a sharp sky. This only happens when the sky changes.

- **Ambient**: from the **Sky** (the default), a **Gradient** or a single **Color**, scaled by
  *Ambient Intensity*.
- **Reflection Intensity** scales how strongly the sky shows in shiny surfaces.

### Fog

For fog lit by the sun (shafts of light) and the sky, see
[Volumetric fog](cameras-and-post-processing.md#volumetric-fog), a post-processing effect.

Fog blends distant surfaces into the *Fog Color*: **Linear** (from *Fog Start* to *Fog End*),
**Exponential** or **Exponential Squared** (clear nearby, thickening quickly), by *Fog
Density*.

## Reflection probes

Outdoors, shiny surfaces reflecting the sky looks right. Indoors it doesn't: a polished
floor in a room should reflect the room. A **Reflection Probe** captures its surroundings
from a point, and shiny surfaces inside its box reflect that instead of the sky.

1. Add one (**Entity > Light > Reflection Probe**) and size its **box** to cover the
   room.
2. Press **Bake** in its inspector (or **Bake Reflection Probes** in **Window > Lighting**,
   or `umbara-cli probes` from the [command line](../command-line.md#probes)).
   Every enabled probe draws the scene around it in six directions, filters it like the sky,
   and saves it as a `.uprobe` next to the scene (in "*Scene* Probes/"). Until then, a
   baked probe reflects nothing: its inspector says so.
3. Bake again when the scene changes.

Its inspector shows what it baked, unfolded (its six faces as a cross), and the Scene view
shows a mirror ball at each probe, reflecting what that probe does.

A **Realtime** probe instead captures what's around it while the game runs (and in the
editor), moving things included: *Refresh* says when, **On Start** (once, when it appears),
**Every Frame** (six more views of the scene each frame: keep them few and small), or
**Via Scripting** (`entity:get_component("Reflection Probe"):render()`, when a script asks:
after a door opens, a light changes).

A baked probe with an **Image** is baked from it instead of the scene: a panorama of its
surroundings made elsewhere (high dynamic range, `.hdr` or `.exr`, 2:1, mapped as a sky's
HDRI is), filtered as a bake is. For surroundings the scene doesn't have: a set lit as it was
somewhere else, another tool's bake.

Its **box** is what it covers; **Blend Distance** is how far inside the box's walls it fades
in, from the sky or the probe next to it (the Scene view draws that inner box when it's
selected). **Box Projection** bends reflections to the box's walls: right for rooms, so reflections line
up with the walls as the camera moves. **Importance** decides which probe wins where two
overlap; objects between probes blend the two nearest. **Intensity** scales its reflection.
**Culling Mask** picks the layers it captures (all by default): what's on the others is left
out of its reflection, as the player's car out of the road's, or small props out of a room's
(baked probes when they're baked, realtime ones each capture).

## Realtime global illumination

Light bouncing round the scene, every frame, on every pixel: **Window > Lighting**, **Realtime
Global Illumination**, **Enabled**. A grid of probes covers the scene (the box round what's
opaque and not skinned, or a [GI volume's](#realtime-gi-volumes)), **Spacing** meters apart
(wider in a big scene: 32 768 probes at most). Every frame each probe sends 64 rays into the
scene, traced on the GPU against it (a hierarchy of its triangles, as the
[path traced view](rendering.md#debug-views)'s); what a ray
meets is lit by every light through a shadow ray and by the grid itself as it was the frame
before, so light bounces on, a bounce more each frame; a ray that leaves sees the sky blurred
(a ray stands for a 64th of the sphere: one meeting the sun's small, bright disc would light
every probe at once for a frame). Each probe keeps the light arriving at it (as spherical
harmonics) and how far it sees each way (a small map of distances).

Every pixel of what isn't lightmapped takes its ambient light from the eight probes round it:
weighted by where it is between them, by whether it faces them, and by whether they see it
(their distances that way), so light doesn't come through walls. It follows the sun, lights
turned on and off, doors opening and what moves, a few frames behind (**Smoothing**: how
much of each frame's light the next keeps; higher, steadier and slower: at 0 each frame's
rays alone light it, and it flickers; 0.9 is steady). **Intensity** scales it. It's what
games use instead of path tracing every pixel (DDGI): a few thousand probes' rays a frame, not
millions.

Surfaces count by their colour and glow, as in the bake; what's skinned or transparent isn't
traced (it's still lit). Where the GPU traces rays in hardware (see
[Rendering](rendering.md)), what moves is where it is in the very frame; elsewhere the scene's
hierarchy is built again on another thread when something moves, at most every couple of
seconds: what moves reaches the bounce that late.
The editor, `umbara-cli` and built games ask the GPU for the biggest buffers it has; a
hierarchy bigger still isn't traced at all, and the probes see only the sky. Lightmapped
surfaces keep their lightmap.

### Per pixel

**Mode** chooses how it finds its light: **Probes** (the grid above, the default) or **Per
Pixel**: rays from every pixel instead, at half the view's resolution (ReSTIR GI). Each frame
every pixel of it picks one of the four it stands for and sends a ray over its surface's
hemisphere (by blue noise); what the ray meets is lit by its glow, every light through a shadow
ray, and the light the scene's cache has there; a ray that leaves brings the sky's. That sample
starts the pixel's reservoir, which takes in the one its surface had the frame before (found
along the pixels' motion, if it's the same surface) and four of its neighbours' (moved to its
own point of view, and checked by a shadow ray), keeping one of them by how bright each is
there: many samples' worth of choosing, for one ray a pixel. The frames add up and a blur that
keeps to each surface (by depth and normal) smooths what's left.

The cache is the scene's light for the bounces after the first: cells of surface a quarter of
a meter wide near the eye and wider further away, each facing one of six ways, made where the
pixels' rays end. Every cell asked for in the last two seconds sends a ray of its own each frame
(a quarter of them, without ray-tracing hardware) and keeps the mean of what they brought,
asking the cache in turn: light bounces on, a frame later each time, and passes its light on
to the bigger cells round it (four and sixteen times as wide). Cells nobody asked for in that
while are freed. The cache is one for every view, its cells measured from the biggest view's
eye.

What has no per-pixel light of its own reads the cache instead: transparent and transmissive
surfaces (what's behind them is on their pixels), what ray-traced reflections land on, and
reflection and light probes' captures. Where a place has no cell of its own (glass, which rays
go through), it takes the bigger cells' round it facing its way, or failing those the biggest
round it facing every way, each by how near its way is.

Per pixel, light follows the scene's own shapes: a corner, a cube on the floor, the gap under
a door, as sharp as the screen (probes are as soft as they're apart). It costs more: a ray a
pixel of a quarter of the view, two shadow rays, and a ray a cache cell, each frame. Measured
in the Nature Cabin sample at 2560 x 1440 on ray-tracing hardware: 2.4 ms a frame, against the
probes' 0.8 ms; but drawing the scene took 2.9 ms less, without eight probes to read a pixel,
so the frame was quicker per pixel (19.3 ms against 21.6). In a room (the Showcase sample's
Lighting scene), 0.8 ms, and the frame about as quick as with probes (4.1 ms against 4.0). Without ray-tracing hardware it's dearer: the same room's took 4.0 ms (7.3 ms a
frame against the probes' 4.0), so on such GPUs, and on the web, Probes is the one to keep.
Spacing and Smoothing don't count.

Screenshots (the editor's, `umbara-cli shot`, `--shot`) build the hierarchy in their first
frame and draw a second and a half of frames before the one they keep, so the bounce is
there and settled, as the game shows it after a while (the same with realtime light probes).

### Realtime GI volumes

In a big scene the probes end up far apart: a hall inside a world a kilometre wide would get
one probe every 30 m or so, cutting through its walls. A **Realtime GI Volume**
(**Entity > Light > Realtime GI Volume**) says where they go: the grid fills its **box**
(centred on the entity, turned and scaled with it) instead of the scene's, **Spacing** apart,
so the hall keeps its probes a metre or two apart. With several, the grid fills the box round
them all. Outside it, surfaces are lit as without realtime GI (by light probes or the sky),
while rays from the probes still meet the whole scene.

## Lightmaps

Probes light a whole object with the light round its centre: a wall's bright side and its
dark corner get the same. **Lightmaps** bake the light that bounced round the scene onto every
part of what doesn't move: an image over its surfaces, each texel the light arriving there
off other surfaces and from the sky, corners and what's under things darker, a red wall's
glow on the floor beside it. Lights' own light stays in real time, with its shadows; the
lightmap is everything else (what the sky's ambient light gives the rest).

1. Mark what never moves **Static > Lightmap** (the Static menu next to the entity's name):
   buildings, floors, walls, terrain. Not what moves or is skinned.
2. In **Window > Lighting**, **Lightmaps**, set how sharp (**Texels Per Meter**), how big
   the image may be (**Max Size**: lower densities are used when everything doesn't fit),
   how many paths each texel averages (**Samples**: more, less noise) and how many times
   light bounces (**Bounces**).
3. Press **Bake Lightmaps**. Each object gets a square of the image as big as its surface
   at that density. Its mesh's second set of texture coordinates says where each part of
   its surface goes; a mesh without them is unwrapped for it (charts of triangles facing
   about the same way, laid flat and packed), the same way every time, so nothing is
   stored for it. Then, on the GPU, paths go out from every texel over its hemisphere
   (traced as the [path traced view](rendering.md#debug-views)'s are), and their light is
   averaged; texels no triangle covered take their neighbours', so the image's filtering
   doesn't bring black in at a chart's edge. The bake goes in `<Scene> Lightmap.ulmap`,
   beside the scene, which points at it.
4. Bake again when the scene changes.

What's lightmapped isn't lit by light probes, and isn't static batched (each keeps its own
place in the image). Surfaces count in the bake by their colour (their material's, tint and
the average of their base map) and glow; textures' detail and transparent surfaces don't.

## Planar reflections

A mirror, still water or a polished floor reflects what's above it exactly, moving things
and what's off screen included: what probes (fixed, from one point) and screen-space
reflections (only what's on screen) can't. Add a **Planar Reflection** to the entity with the
flat surface's mesh renderer (a Plane, a quad of water): its surface is the entity's place,
facing its up (+Y). Each frame the camera's view is drawn again, reflected across that
plane, with what's below the plane left out (**Clip Offset**: meters below it still shown,
so what touches it doesn't float), and the surface reflects that image instead of its probes:
fully where it's smooth, giving way to them as it gets rough. Make its material metallic
and smooth for a mirror; less for water or a floor that only partly reflects.

- **Resolution**: the share of the camera's resolution the reflection is drawn at (0.25 to
  1). It's a whole second view of the scene (without anti-aliasing, ambient occlusion, bloom
  or screen-space reflections): keep it at 0.5 or less where it can be.
- **Intensity**: how strong the reflection is.
- **Blur**: how much softer it gets the higher above the surface what it reflects is, in
  meters of spread for each meter of height: a polished floor is sharp where a tyre touches
  it and soft towards a car's roof (0.1 to 0.3 for one); 0 keeps it a sharp mirror
  throughout. The reflection is halved down a few times and each pixel read from the halving
  as wide as its blur, so a wide blur costs what a narrow one does.

Each camera reflects only the nearest planar reflection it sees (on its culling mask's
layers); the Scene view draws it too.

## Light probes

Ambient light comes from the sky: the same under a roof as in the open, never tinted by the
walls round it. Lights do the direct part, but what bounces off surfaces (light under a
bridge, a red glow beside a red wall) needs probes. A **Light Probe Group** fills a box with
probes, each holding the light arriving at it from every direction (as spherical harmonics:
nine colours); what's drawn inside the box takes its ambient light from the eight probes
round its centre, blended by where it is, instead of the sky's. It's what lights things that
move, as they move: a car driving under a bridge darkens, a character beside a lit wall
takes its colour.

1. Add one (**Entity > Light > Light Probe Group**) and size its **box** over where things
   go (the Scene view draws it, and each probe while it's selected).
2. Set **Spacing**, the meters between probes (at most 32 along each side): closer probes
   catch smaller changes in the light and take longer to bake.
3. Press **Bake Light Probes** in **Window > Lighting**. Each probe sees the scene as a
   reflection probe at its place would (the sky, lights, what's lit), and keeps it in the
   group: nothing is written next to the scene. **Bounces** (3 at first) bakes them again
   that many times, what's inside the groups lit each time by the bake before: light that
   bounced off one wall onto another, which a room of pale walls is full of (the probes'
   light about doubles there); 1 keeps only what bounced once, off what lights light. Each
   bounce is a bake more. Until then, or after its box or spacing
   change, a group lights nothing (the Lighting tab counts those not baked yet).
4. Bake again when the scene changes.

**Intensity** scales the light it gives. Where groups overlap, the first in the hierarchy
lights what's in both. Bakes leave out what earlier bakes gave: baking twice gives the same.

### Probe anchors

A Mesh Renderer reads its light probes and [reflection probes](#reflection-probes) at the
centre of its bounds. Its **Probe Anchor** names another entity to read them at instead:
- the parts of something big lit as one (a ship's pieces, all at its centre, not each part
  picking different probes);
- something lit as if it stood elsewhere: a model carried out of the room it was lit in, still
  taking the room's light.

The anchor is read where it is each frame, wherever the renderer is. A renderer with an
anchor isn't put in a [static batch](rendering.md#static-batching).

### Realtime light probes

With **Mode** set to **Realtime**, nothing is baked: while the game runs (and in the editor),
every probe sends 64 rays a frame into the scene, traced on the GPU against what's opaque
and not skinned (a hierarchy of the scene's triangles, built again when something moves). What
a ray meets is lit by every light through a shadow ray and by what the probe found the frame
before, so light bounces round the scene a little more each frame; rays that leave see the
sky (blurred, so that the sun's disc doesn't flash). Each frame's light blends with the last's: it follows the sun as it moves, a light
turned on or a door opened a few frames behind. The probes' light comes back from the GPU a
frame or two late, and lights objects as baked probes do.

Surfaces count by their colour (their material's, tint and the average of their base map)
and glow; textures' detail and transparent surfaces don't. Keep groups to the probes they
need: each probe is 64 rays a frame, and each ray's shadow rays one more per light.
