# Cameras and post-processing

## Cameras

Every enabled **Camera** draws, the lower **Depth** first. Its fields:

| Field | Meaning |
|---|---|
| Projection | **Perspective** (things get smaller with distance) with a vertical **Field Of View** in degrees, or **Orthographic** (no perspective) with **Orthographic Size**, half the view's height in meters. |
| Near, Far | The nearest and farthest distances drawn. Keep *Near* as large as you can: depth precision depends on it. |
| Clear Flags | What the image starts from: **Skybox** (the scene's sky), **Solid Color** (*Background*), **Depth Only** (what cameras before it drew, with depth cleared: to draw a weapon or a 3D HUD on top) or **Nothing**. |
| Culling Mask | The [layers](scenes-and-entities.md#tags-and-layers) it sees. |
| Depth | Drawing order: lower first. |
| Anti Aliasing | How it smooths the stairs along edges: **None**, **FXAA** (fast, a little soft), **SMAA** (sharper edges, the default) or **TAA** (temporal: the smoothest, also on thin details and shimmering). A camera's own, not a volume's: TAA builds each frame on the camera's earlier ones, and a minimap or a UI camera can go without. With DittoSR upscaling, use None: DittoSR already smooths edges. See [Rendering](rendering.md#anti-aliasing). |
| MSAA | Multisample anti-aliasing: **Off** (the default), **2x**, **4x** or **8x** samples a pixel. Smooths the edges of opaque objects and the sky exactly, with no blur, at the cost of drawing them into bigger images (more memory and bandwidth: 4x is the usual choice). It doesn't smooth transparent objects, shiny highlights that flicker or cutout leaves; combine it with *Anti Aliasing* (FXAA or SMAA) for those. Where the GPU can't tell whether 2x or 8x work, 4x is used. |
| Viewport X, Y, Width, Height | Its part of the screen, from 0 to 1, from the bottom left: split screen, picture-in-picture. |
| Post Processing | Whether [volumes](#volumes) finish its image. Off: no effects at all (no ambient occlusion or tonemapping either; its *Anti Aliasing* still applies). |
| Volume Mask | The layers whose volumes reach it. |
| Focus Distance | Where its lens is focused (meters), for a [depth of field](#depth-of-field) that takes its focus from the camera. Animate it to pull focus from shot to shot. |

### Render textures

A **render texture** (`.urt`, from **Create > Render Texture**) is an image a camera draws
into instead of the screen. Give the camera a **Camera Target** component naming it, then use
the render texture as any texture: a material's Base Map or Emission Map, or a Mesh Renderer's
texture. Security monitors, mirrors, minimaps. Its size is set in the Inspector.

Cameras drawing into render textures draw before the ones drawing to the screen, so the
screen always shows this frame's image.

## Post-processing

How an image is finished is a **post-processing profile** (`.upost`): an asset, so several
volumes or scenes can share one, and a project can have several (*Day*, *Night*,
*Underwater*). Create one from the Project panel (**Create > Post-processing Profile**) and
select it to edit it in the Inspector. A new project has one, `Assets/Settings/Post
Process.upost`.

### Volumes

Profiles reach cameras through **volumes**: entities with a **Volume** component
(**Create > Volume** in the Hierarchy). A new scene has one, *Post Process Volume*, a global volume.

| Field | Meaning |
|---|---|
| Mode | **Global**: every camera, wherever it is. **Local**: cameras inside its *Shape*, and near it. |
| Profile | The post-processing profile it applies (empty: the graphics settings' default one). |
| Weight | How much it counts, from 0 to 1. |
| Priority | Volumes with a higher priority blend over those with a lower one. |
| Shape, Size, Radius | A local volume's box (*Size*) or sphere (*Radius*), moved, turned and scaled with its entity. The Scene view draws it. |
| Blend Distance | How far outside its shape a local volume fades in, in meters (0: only inside). |

What a camera shows is worked out each frame from where it is:

1. It starts from the graphics settings' **Post Profile** (what cameras show where no volume
   reaches).
2. Every enabled volume that reaches it (on a layer in the camera's *Volume Mask*) blends
   over it, the lowest priority first: global ones by their *Weight*, local ones by their
   *Weight* inside their shape, less and less over their *Blend Distance* outside it.
3. Only the effects a volume's profile has take part. A cave's local volume whose
   profile only has *Exposure* and *Vignette* on darkens and closes in the image as the
   player walks in, and leaves bloom and tonemapping as the global volume set them. An
   effect the profile has but turns off (its checkbox unticked) fades out what's under it:
   a volume whose *Ambient Occlusion* is unticked turns the default profile's off. One
   taken out with **Remove Effect** is left as it is under it.

Scripts can change a volume's effects while the game runs, for that volume alone
([`post_volume`](../scripting/components.md#a-volumes-effects): an options menu turning
motion blur off on the global volume).

Numbers and colours are interpolated, so walking into a volume eases into its look; choices
(the tonemapper, the ambient occlusion method) switch as soon as the volume counts at all. The
Scene view shows the volumes reaching it, wherever it looks from.

### Effects

A profile lists the effects it uses, a section each, as the Inspector shows them: each folds
open and closed, its checkbox turns it on or off, and its menu's **Remove Effect** takes it off
the list. **Add Effect**, under them, lists the rest. A new profile starts empty:
tonemapping, bloom, ambient occlusion, exposure, reflections and the others are added when wanted. An
effect a profile doesn't list isn't in it, tonemapping too. Where no volume turns an effect on, it
leaves the image as it is (tonemapping off: colours clipped at white; ambient occlusion and
reflections off: their passes skipped for that camera). Anti-aliasing isn't one: it's each
[camera](#cameras)'s. The effects:

### Tonemapping and exposure

The scene is lit in HDR: values can go far above 1. The **tonemapper** maps that range to the
screen:

| Tonemapper | Look |
|---|---|
| None | Clipped at white: only for scenes kept within range. |
| **Neutral** (the default) | Khronos PBR Neutral: colours as they are, highlights rolled off gently. Good for products and stylised games. |
| AgX | Filmic: bright colours go towards white as in photographs; very natural with strong light. |
| ACES | Contrasty and warm, a classic film look. |
| Lookup | A lookup table made for it (*Lookup*): the tonemapping and the grade in one, as a grading tool made them. |

**Lookup** takes the image encoded in LogC (the log curve camera footage is graded in: mid
grey at 0.39, 0 to 1 covering linear light from black to about 59) and looks up
the screen's colours in the table: what grading tools export as a "LogC to Rec.709" LUT.
*Contribution* (0 to 1) shows that much of it over Neutral; without a table it's Neutral.

**Exposure** (in stops: +1 doubles the brightness) is **Fixed** or **Automatic**: measured from
the image (a histogram of its brightness, the darkest and brightest tenths left out) and
followed over time as eyes adapt, at *Adaptation Speed*, between *Auto Exposure Min* and
*Max*. With automatic exposure, *Exposure* is added to what it measures.

**Local Exposure** exposes each area of the image on its own, after the exposure: each is
brought towards a mid grey, so the shade under a roof is lifted and a sunlit wall toned down,
while the contrast within each area (its texture, its edges) is kept. *Strength* (0 to 1, 0.5
by default) is how far: at 1, halfway in stops. *Limit* (0.5 to 4 stops, 2 by default) is the
most an area is brightened or darkened. Its areas are an eighth of the image's size, smoothed
among neighbours alike in brightness, and each pixel takes them by how near their brightness
is to its own: a bright window doesn't darken the wall around it into a halo. Cheap: two
passes at an eighth of the size.

### Bloom

Light above *Bloom Threshold* glows into its surroundings: *Bloom Intensity* sets how much,
*Bloom Scatter* how far, *Bloom Tint* its colour. It's built from a chain of downsampled
copies of the image, blurred and added back.

### Colour grading and vignette

- **Temperature** (warmer above 0) and **Tint** (green to magenta) balance white.
- **Contrast** and **Saturation**, from -1 to 1.
- **Shadows Tint** and **Highlights Tint** colour the dark and bright parts.
- **Vignette** darkens the image's edges: *Intensity*, *Smoothness* and *Color*. It follows the
  screen's shape (on a wide screen its sides darken as much as its top and bottom); *Rounded*
  makes it a circle instead, whatever the screen's shape.
- **Chromatic Aberration** splits the colours towards the edges (red out, blue in), as a lens
  that doesn't focus them alike: *Intensity* 0 to 1, subtle below 0.1.

### Colour grading (advanced)

**Color Grading** goes further than the adjustments above, in this order:

1. **Channel mixer**, on the image before tonemapping: *Red Out*, *Green Out* and *Blue Out*
   say how much of the red, green and blue in each channel takes (R, G, B). (1, 0, 0),
   (0, 1, 0), (0, 0, 1) leave the image as it is; a red out of (0.3, 0.6, 0.1) for each
   channel makes it black and white.
2. **Lift, gamma and gain**, on the tonemapped image as a screen shows it, per channel:
   *Lift* raises the shadows (0: none), *Gamma* the midtones (1: none, above 1 brighter),
   *Gain* multiplies the highlights (1: none). A little blue lift and orange gain is the
   classic teal and orange.
3. **Hue Shift** turns every colour round the colour wheel (degrees).
4. **Curves** (from what comes in, 0 to 1, to what goes out): *Master Curve* for every
   channel, then *Red*, *Green* and *Blue Curve*. Along the colour wheel (0 to 1 from red,
   by yellow, green, cyan, blue and magenta back to red), *Hue Vs Hue* shifts each hue (0.5:
   none, 0 and 1 half a turn either way) and *Hue Vs Saturation* saturates it (0.5: as it is,
   0 grey, 1 twice as much). *Luminance Vs Saturation* does the same by brightness (to keep
   the shadows from getting too colourful, for instance).

5. **Lookup** (a lookup table, LUT), last: every colour of the graded image, as a screen shows
   it, replaced by the table's. *Lookup Contribution* (0 to 1) is how much of it shows.

Curves left straight cost nothing. Volumes blend lift, gamma, gain, the mixer and the hue
shift smoothly; curves change as soon as the volume counts. A volume's lookup table fades in
by its weight (its contribution blended from none).

### Lookup tables (LUTs)

A lookup table is a cube of colours: what each colour in becomes. Grading tools export them as
`.cube` files: dropped into the project, one is a texture of kind **Lookup Table (LUT)**, read
in high dynamic range and kept exactly as it is (never compressed or scaled down, in the
editor or in a build). Sizes from 2 to 128 a side; 3D tables only, over the domain 0 to 1.

An image can be one too: a strip `size²` wide and `size` tall (1024 × 32 for 32 a side),
slice after slice along blue, red across each slice and green down it. Set its **Texture
Type** to *Lookup Table (LUT)*, or it's compressed in builds like any image. **Create >
Neutral LUT** in the Project window makes one that changes nothing: put it beside a
screenshot in an image editor, grade both alike, and the graded strip grades the game the
same way.

A table costs a look-up a pixel: it's the cheapest way to a complex grade.

### Ambient occlusion

Ambient occlusion darkens creases, corners and contact areas, where the surroundings block
the light coming from all around. It's computed on screen from depth and normals, and only
darkens **ambient** light (direct light already has shadows). Its *Mode* (the technique),
*Quality* (Low, Medium or High: more samples, smoother and more accurate), *Intensity* and
*Radius* (meters) are in the profile:

- **GTAO** (ground-truth AO) searches for the horizon in a few directions around each pixel
  and integrates what it hides.
- **CORTAO** traces rays against circular occluders built from depth, through a lookup
  table. It stays closer to ray-traced references and steadier between quality levels. The
  default. Its few rays a pixel leave grain; **Denoise** (on by default) smooths it with a
  blur that keeps edges: two cheap passes along rows and columns, each weighing its
  neighbours by distance, by how close their depth is and by how alike their normals are, so
  creases and silhouettes stay sharp. It makes Low quality usable and High smooth.

*Resolution* is Full (every pixel, the default) or Half: worked out on a quarter of the
pixels, then brought back up to full by depth (each pixel from the four around it, those
nearer in depth counting more), so its shade doesn't spill over an edge onto what's in front.
Half costs about a quarter as much, and is softer: thin creases lose some of their shade.

### Depth of field

What's nearer or farther than the focus blurs, as through a camera's lens. *Focus Distance*
(meters) is sharp. *Quality* is how many samples each pixel's blur takes: Low 16, Medium 32,
High 64 (wide blurs smoother, at a cost). Blurs are given in pixels on a 1080-line screen, as
wide on any screen. Sharp things in front don't smear over blurred ones behind them.
*Focus Distance Mode* **Camera** takes the camera's own *Focus Distance* instead: each camera
focused where it is, its focus animated with the camera (a clip's `Camera.focus_distance`
track) to pull focus; **Volume**, the default, the volume's.

Its *Mode* says how much each thing blurs:

- **Manual**: *Focus Range* around the focus stays sharp. In front of it, things blur over
  *Near Transition* meters up to *Near Blur*; behind it, over *Far Transition* up to *Far
  Blur*. A blur of 0 keeps that side sharp (a background-only blur, for instance).
- **Physical**: as a real lens on a full-frame sensor (24 mm tall). *Focal Length*
  (millimeters) and *Aperture* (the f-number) set how deep the focus is: a longer lens or a
  wider aperture (a smaller f-number: f/1.4 against f/16) leaves less in focus. A *Focal
  Length* of 0 takes the camera's: the one its field of view gives on that sensor (a narrow
  view, a long lens), so zooming in blurs the background more, as a real zoom does. Nothing
  blurs more than *Max Blur*.

### Motion blur

What moves fast across the screen (or everything, when the camera turns) smears along its
motion: *Intensity* is the share of a frame's motion smeared (0.5 is a camera's usual shutter).
It uses the motion vectors the frame already has, and extends over what's beside a moving
object.

### Global illumination

Light bouncing off what's on screen onto what's near it: a sunlit red wall tints the floor
beside it. At a fraction of the resolution, each pixel casts a few rays over its hemisphere
through the depth buffer; what a ray meets first gives its lit colour back. Two blurs aware
of depth and normals smooth it, and it's brought back up by depth and normal and added to the
lit image, after the opaque pass (reflections then show it), before the sky and transparent
surfaces. It's a local bounce on top of the scene's ambient light, lightmaps or probes; what's
off screen gives nothing. For a cheap start: *Resolution* Quarter, 2 rays, 6 steps.

- *Intensity* (0 to 4) and *Diffuse Reflectance* (0 to 1), multiplied: how much light comes
  back. 0 skips the passes.
- *Resolution*: Full (every pixel), Half (a quarter of the pixels, the default), Third or
  Quarter. Lower is cheaper, and loses thin things and edges; Full is the sharpest, at four
  times Half's cost.
- *Rays* (1 to 8) a pixel and *Steps* (4 to 32) a ray: more rays, less noise; more steps,
  small things found farther away.
- *Radius*: how far rays go (meters). *Thickness*: how far behind what's seen a hit may be
  (more finds more, and leaks more).
- *Radiance Clamp*: the brightest a sample may be, so glowing and shiny things don't spread.
- *Max Distance*: surfaces farther from the camera get none, fading over its last fifth.
- *Refine Hits* narrows each hit down with two more checks. *Hit Rejection* (0 to 1) drops
  hits off the ray, nearly in the receiving plane, facing away or seen edge-on: fewer leaks
  and object-shaped patches, a little valid light lost. Against patches: Refine Hits on, Hit
  Rejection 0.75 to 1, Half resolution, Thickness 0.1 to 0.2.
- *Spatial Radius* (1 to 2): the blur's spacing. Wider is smoother and loses detail.
- *Temporal Smoothing*, with *Temporal Weight* (0 to 0.95): accumulated over frames by the
  camera's motion, each tap checked by depth and kept within what's around it now; less
  noise, a little trailing behind moving things. It starts again after a cut (1.5 m or 35° in
  a frame) or a setting change.
- *Ambient Override*, with *Ambient Removal* and *Ambient Reflectance*: the scene's ambient
  light taken out (estimated with a uniform reflectance) before the bounce goes in, from the
  light rays bring back and from the receiving surfaces. An estimate: it can take some direct
  or glowing light too.
- *Keep Shadows* (0 to 1, 0.75 by default): how much shadows stay over the bounce. At 0 it's
  added everywhere alike, and can light a shadow up as brightly as the sun; at 1 each colour
  of a pixel is at most doubled, so a shadow keeps its darkness and takes the bounce's tint,
  while lit surfaces get all of it (and a surface gets little of a colour it doesn't show).
  Above 0 the image is read and written again: a full-screen pass more.
- *Debug*: the bounce light alone, in place of the image.

### Reflections

Shiny surfaces reflect the scene around them, in place of the sky or probe. *Tracing* says
how they find it:

- **Screen Space**: each reflecting pixel marches along its reflected ray through the depth
  buffer (in even steps across the screen) and, where it hits something, shows it. Only
  what's on screen can be reflected: rough surfaces, rays leaving the screen and distant
  hits fade back to the environment's reflection, so there are no hard edges.
- **Ray Traced** (with *Ray Tracing* on in [the graphics settings](rendering.md#graphics-settings);
  screen-space otherwise): each pixel's ray is traced through the scene's hierarchy for
  rays, so what's behind the camera, off screen or hidden shows too. What a ray meets is
  lit as realtime global illumination lights it: its colour (its texture's average) by the
  lights, through shadow rays (two a pixel, towards lights chosen by how much each gives
  there: however many lights reach, the frames add up to all of them), and the grid's light
  there; without it, the [light probes'](lighting.md#light-probes) round what it met (their
  average, the same from every side), or the sky's. Rough
  surfaces turn their ray by their roughness, one ray a pixel a frame; the frames add up
  where the camera keeps still and neighbouring pixels are averaged, so a rough reflection
  is soft rather than grainy. Skinned and transparent objects aren't reflected.

An intensity of 0 skips the pass. The Inspector shows the screen-space settings only while
*Tracing* is Screen Space.

- *Intensity*, and *Distance*: how far rays go (meters).
- *Quality* (screen space): steps along each ray (Low 16, Medium 32, High 64, never more
  than the pixels it crosses): fewer gaps where rays pass thin things, and the blur takes
  more taps.
- *Thickness* (screen space): how thick what's on screen is taken to be (meters). Thicker, rays hit what
  they pass just behind; thinner, they slip behind thin things less wrongly.
- *Max Roughness*: surfaces rougher than this (0 to 1) reflect only the sky or probe.
- *Blur* (screen space): rough surfaces blur what they reflect, more the rougher they are and the farther
  the reflected thing is beyond them (as a glossy reflection spreads). 0 keeps every
  reflection mirror-sharp.

### Sharpening (CAS)

Contrast adaptive sharpening makes the final image crisper where it's soft (after upscaling,
temporal anti-aliasing or FXAA) and less where it already has contrast, so edges don't ring
and noise doesn't grow. *Sharpness* goes from 0 to 1. It's the last pass, after anti-aliasing.

### Volumetric fog

Fog that light passes through. The sun lights it where it reaches it, through its shadows:
where it shines between things (trees, windows, the gaps in a fence) the fog shows shafts of
light, brightest looking towards the sun; a sun with clouds casts their shadow in it too.
Point and spot lights light the air round them (a spot light its cone), through their
shadows when they cast them, and the sky lights it everywhere. Unlike the scene's
[fog](lighting.md#fog), which only blends distant surfaces into a colour, it's lit, it's
thicker low down, and it veils the sky and transparent objects too.

| Field | Meaning |
|---|---|
| Density | How thick, per meter, at the *Base Height*. 0.01 is a light haze, 0.1 thick fog. |
| Base Height, Height Falloff | Where it's thickest (world height), and how fast it thins above (per meter; 0: the same everywhere). |
| Anisotropy | How it scatters light: 0 evenly in every direction, towards 1 mostly forward (glowing around the sun and lamps, shafts brightest towards them), negative backwards. |
| Tint | Its colour. |
| Sky Light | How much the sky lights it (0: only the sun and lamps). |
| Local Lights | How much point and spot lights light it (0: none). |
| Max Distance | How far from the camera it's drawn (meters). |
| Quality | How finely it's worked out: Low in tiles of 16 × 16 pixels by 32 slices of depth, Medium 16 × 16 by 64, High 8 × 8 by 64. |

It's worked out on a grid of cells lined up with the camera (froxels): tiles of the screen
by slices of depth, thin near the camera and thicker further away, up to *Max Distance*.
Each frame lights every cell at another point inside it and blends that with the last
frame's grid where the cell was then, so the grid's coarse steps smooth out over a few
frames; a camera cut starts it afresh. Then it's added up along the view and laid over the
image by each pixel's depth, after transparent objects. Orthographic cameras see it along
their parallel rays. Shafts need the sun to cast shadows (the directional light with
*Shadows* on). A light that moves or changes quickly takes a few frames to settle in the fog,
and the fog round a thin object in front of a bright one can spill a little past its edges
(a tile's width). The Profiler shows its cost as *Volumetric Fog*. Volumes blend it like the
other effects: a cave or a forest can have thicker fog than outside.

### God rays

Shafts of the sun's light streaming across the screen from behind what's in front of it:
the edges of trees, buildings and clouds, a doorway against a bright sky. They're made from
the bright sky on screen, walked towards the sun (the first directional light), so they're
cheap and need no fog, but they only show while the sun is on screen or near its edges, and
fade as it leaves.

| Field | Meaning |
|---|---|
| Intensity | How bright they are. |
| Threshold | How bright the sky must be to light them: lower, more of the sky does (the sun's disc is the brightest). |
| Ray Length | The share of the way to the sun they reach (0 to 1). |
| Decay | How fast they fade along their length: closer to 1, longer shafts. |
| Quality | Samples along each: Low 32, Medium 64, High 96. |
| Tint | Their colour. |

They're worked out at half resolution, after volumetric fog. The Profiler shows their cost as
*God Rays*. With volumetric fog, its own shafts follow the sun's shadows in the air instead.
