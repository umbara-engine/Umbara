# Materials and textures

A **material** says how a surface looks: a **shader** and the values of its properties.
Mesh Renderers use one (the *Default* material when none is set), and models bring their
own. Create one from the Project panel (**Create > Material**) and select it to edit it in the
Inspector; changes show at once. Its **Shader** is Standard (the default), Unlit, one of the
engine's other [shaders](shaders.md#the-built-in-shaders) (Vegetation, Triplanar, Terrain, Toon,
Matcap) or one of the project's; the settings below it are the shader's properties.

Selecting an entity shows, under its components, a block for each material its Mesh
Renderers use: a sphere drawn with it, its name and shader, and (click the header to fold it)
its settings, edited right there for every renderer that uses it. A model's own materials
are shown read only: **Extract Material** copies one into a material asset beside the model
and switches the renderers that used it to the copy (undoable), so it can be changed.

## The Standard material

**Standard** is physically based (PBR), with the metallic/smoothness workflow: you describe
what the surface *is*, and it looks right under any light.

| Setting | Meaning |
|---|---|
| Base Color, Base Map | The surface's colour (for metals, the colour of their reflections). The map multiplies the colour. Its alpha is the surface's opacity. |
| Metallic | 0 for everything but bare metal; 1 for metal. Rarely in between. |
| Smoothness | 0 rough (chalk, rubber), 1 mirror-like (polished metal, wet surfaces). |
| Mask Map | Metallic, occlusion and smoothness in one texture (see below). |
| Occlusion | How strongly the mask map's occlusion darkens ambient light. |
| Normal Map, Normal Scale | Small bumps and grooves, without more geometry. |
| Emission, Emission Intensity, Emission Map | Light the surface gives off: screens, lamps, lava. Above 1 it glows with bloom. |
| Subsurface, Subsurface Color, Subsurface Spread, Thickness | Light that goes in under the surface (skin, wax, marble, leaves); see below. Off by default. |
| Clearcoat, Sheen, Anisotropy, Transmission, Specular | Optional layers: varnish, the glow of cloth, stretched highlights, glass, and the strength of reflections; see below. Each off by default. |
| Tiling, Offset | How many times the textures repeat across the surface, and where they start. |
| Specular Highlights | The lights' shiny spots. Off for matte surfaces, a little cheaper. |
| Reflections | The sky's and probes' reflections. |

### The mask map

To read fewer textures (it matters on phones) metallic, occlusion and smoothness are packed
into one image, the **mask map**:

| Channel | Holds |
|---|---|
| R | Metallic |
| G | Ambient occlusion |
| B | (unused) |
| A | Smoothness |

When the mask map is set, its channels multiply the Metallic and Smoothness values: set both
to 1 to use the map as it is. glTF
models' metallic-roughness and occlusion textures are converted to a mask map on import
(roughness becomes smoothness).

### Subsurface

Skin, wax, marble, jade, milk and leaves let light in: it spreads under the surface and comes
out softened and tinted, and through where they're thin (an ear's edge, a leaf against the
sun). Turn on **Subsurface** for them:

- **Subsurface Color**: the colour light takes under the surface. Skin's is red (blood): its
  shading turns warm where light gives way to shadow, never grey.
- **Subsurface Spread**: how far light goes under it, how softly it turns to shadow.
- **Thickness**: how much light it stops coming through from behind: 0 thin as a leaf, 1 none
  through (most of a body).

Each light's diffuse part wraps round past where the surface turns away, further in the
channels the colour holds, and the edges of shadows on it (not their dark middles) soften the
same way; from behind, light comes through as it's thin, brightest along the light's own
direction.

With **Subsurface Scattering** on in *Project Settings > Graphics* (the default), the diffuse
light is spread across the screen as far as it would go under the surface, a channel at a
time (skin's red furthest), over the surface only (depth keeps it from spreading onto what's
behind): shadows on a face soften and warm, pores and lips blur a little, as real skin does.
That's two passes over the screen while such a surface is in view, nothing otherwise. Without
it (the setting off, or with MSAA) the light wraps round as above. A material with Subsurface
costs a little more to light than an ordinary one; materials without it, nothing.

Project shaders get the same with their surface's `subsurface` and `thickness`
([shaders](shaders.md)).

### Layers: clearcoat, sheen, anisotropy, transmission, specular

Some surfaces need more than a colour, a metallic and a smoothness to describe. Standard has
five optional layers for them, each with a toggle; turned on, its settings appear under it in a
section of their own (click its title to fold it).

**Clearcoat** is a clear varnish over the surface: car paint, lacquered wood, carbon fibre, a
bowling ball. It has its own sharp highlight and reflection on top of the surface's own, which
can stay rough under it (a metallic flake paint under a mirror-like coat). **Clearcoat
Strength** is how much varnish there is, **Clearcoat Smoothness** how smooth it is. The coat
follows the mesh's shape, not its normal map, as real varnish fills the bumps under it. The
light it reflects doesn't reach the surface below, so the surface darkens a little where the
coat shines (at the edges most). With screen-space or ray-traced reflections on, the coat's
reflection is the one they draw.

**Sheen** is the soft glow of fibres standing out of a surface: velvet, satin, felt, dust,
peach skin. It brightens where the surface turns away from you, in **Sheen Color**. **Sheen
Roughness** low keeps it to a thin glow at the very edges (satin); high spreads it wider
(velvet). The surface under it gives up as much light as the sheen takes, so it doesn't get
brighter overall.

**Anisotropy** stretches highlights along a direction: brushed metal, a vinyl record, hair,
satin. **Anisotropy Strength** is how stretched they are; the direction is the mesh's tangent
(the way its texture's U runs) turned by **Anisotropy Rotation** degrees towards V. Reflections
of the sky and probes stretch the same way (approximately). The mesh needs texture coordinates
for its tangents to mean something.

**Transmission** lets light through: glass, water, clear plastic, ice. The surface shows the
opaque scene behind it, bent through the object and blurred as rough as the surface is (frosted
glass), with its highlights and reflections on top. **Transmission Amount** is how much light
goes through instead of the surface's colour; **Transmission Thickness**, in meters, how thick
the object is under the surface (scaled with the object): 0 for a thin sheet like a window,
which shows what's behind straight through; more for a solid (a glass ball, a bottle of water)
which bends what's behind it. **Attenuation Color** and **Attenuation Distance** tint the light
the deeper it goes: white light comes out in Attenuation Color after Attenuation Distance
meters (deep water turning blue-green, thick green glass). The colour behind is tinted by the
Base Color too, as coloured glass does. **IOR** (index of refraction) sets how strongly it
bends light and how much it reflects: 1.33 water, 1.5 glass, 2.4 diamond.

A transmissive material is drawn after opaque surfaces, back to front like transparent ones,
and casts no shadow. It shows only opaque surfaces behind it: transparent and transmissive
ones behind it aren't seen through it, and lights shining through it don't light what's behind
it differently. Its Surface mode still works: Transparent or Fade let its alpha fade it out too.

**Specular** sets how strongly the non-metal part of the surface reflects: **Specular
Strength** scales its reflections and highlights (0, none: a matte, dull look), **Specular
Color** tints them where the surface faces you (not at its edges), and **IOR** sets how much a
dielectric reflects to begin with (1.5, the default, is what every Standard material reflects
without it; skin about 1.4, gemstones 2 and more). Metals keep their own reflections.

Clearcoat and Transmission can read one more texture, the **Layers Map** (a *Data* texture,
like the mask map; shown while either is on). Its channels multiply their settings:

| Channel | Holds |
|---|---|
| R | Clearcoat strength |
| G | Clearcoat smoothness |
| B | Transmission amount |
| A | Thickness |

Each layer costs a little more to light while it's on, nothing while it's off. Transmission
costs most: while a transmissive material is in view, the screen behind it is copied and
shrunk into smaller copies for rough glass to read (the copy is shared with project shaders
that read the scene behind). Ray-traced lighting (the path tracer, ray-traced global
illumination and reflections) sees a material by its colour alone, without its layers.

glTF models' clearcoat, sheen, anisotropy, transmission, volume, IOR and specular extensions
(`KHR_materials_clearcoat`, `_sheen`, `_anisotropy`, `_transmission`, `_volume`, `_ior`,
`_specular`) turn the matching layers on when a model is imported, with their values; their
clearcoat, clearcoat roughness, transmission and thickness textures are combined into a layers
map. Their sheen, anisotropy, specular and clearcoat normal textures aren't read: the layers
use their values over the whole surface.

Project shaders don't have these layers.

### Unlit

**Unlit** shows its colour and texture as they are: no lights, no shadows. For effects, UI in
the world, or a stylised look.

## Surface modes

| Mode | Use |
|---|---|
| Opaque | Solid surfaces. The default and the cheapest. |
| Cutout | Holes where the base map's alpha is under the *Alpha Cutoff*: leaves, fences, hair cards. Still drawn as opaque. |
| Transparent | Glass, plastic: alpha fades the colour, but reflections and highlights stay. |
| Fade | Alpha fades everything, reflections included: things appearing or disappearing. |
| Additive | Added to what's behind it (by its alpha): brighter, never darker. Glows, fire, energy, particles. |

Transparent, Fade and Additive surfaces are drawn after opaque ones, back to front, and don't write
depth. **Double Sided** draws both faces of each triangle (leaves, thin cloth); materials
imported with a model start one-sided, whatever the file says. **Back Faces** says how the back
faces are lit: **Flipped** (the default) as facing away from the front, each side lit as the
side it is; **Same as Front** as the front faces, from whichever side the light comes, and seen
as from the front's side. Foliage cards want *Same as Front*: flipped, a tree seen against the
sun shows half its leaves' dark sides and looks nearly black.

**Vertex Colors** (Standard and Unlit, on by default) multiplies the mesh's vertex colours into
the base colour. Turn it off where a model's vertex colours aren't colours: some exporters and
tools fill them with data for other shaders (a whole fence painted blue).

## Texture import settings

Select a texture in the Project panel to set how it's imported:

| Setting | Meaning |
|---|---|
| Texture Type | **Color** (read as sRGB), **Normal Map** (linear, compressed as two channels in builds) or **Data** (masks, linear). A normal map or mask map set as Color would look wrong. |
| Max Size | Larger images are scaled down to this on their longer side. |
| Filter | **Point** (blocky, for pixel art), **Bilinear** or **Trilinear** (smooth between mipmaps too). Materials, particles and interface images all follow it. |
| Wrap | **Repeat**, **Clamp** (edges stretch) or **Mirror**. |
| Anisotropy | Sharper textures seen at a slant (floors, roads): 1 is off, up to 16. |
| Mipmaps | Smaller copies for far away: smoother and faster. Off only for UI-like textures shown at their own size. |
| Sprite Sheet | Columns × rows of frames (1 × 1: one picture). Each frame is a texture of its own wherever one is picked (`Name › 3`; `GUID#f3` in files and scripts, counting from the top left, row by row): a Mesh Renderer or UI Image shows only that part. **Create Clip** makes an animation clip of the frames in turn. |
| Compression | How builds carry it. **Normal Quality** (the default): BC1 for opaque colour (½ byte a pixel), BC3 with alpha (1 byte). **High Quality**: BC7 (1 byte a pixel), much closer to the original, for textures where BC1's blocks show (gradients, UI, detailed art). **None**: as it is (4 bytes a pixel). Normal maps use BC5 and HDR images BC6H unless it's None. |

In builds, textures are block-compressed for the GPU as their **Compression** says, with their
mipmaps, so they load fast and take a quarter to an eighth of the memory. The editor shows
them as they are.
