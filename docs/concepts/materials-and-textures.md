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
