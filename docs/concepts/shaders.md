# Shaders

A **shader** decides how a material's surface looks. Umbara comes with these:

- **Standard**: physically based (metallic/smoothness), with base, mask, normal and emission
  maps. See [Materials and textures](materials-and-textures.md).
- **Unlit**: its colour as it is.
- **Vegetation**, **Triplanar**, **Terrain**, **Toon**, **Matcap** and **Impostor**: written as
  a project's shaders are, see [The built-in shaders](#the-built-in-shaders).

Projects can add their own: `.ushader` files with a **surface function** in WGSL (the language
of WebGPU). A surface function says *what* the surface is at each point (its colour, normal,
smoothness, light it gives off…); the engine does the rest: every light and its shadows,
ambient light and reflections, fog, ambient occlusion, screen-space reflections, the depth
prepass, the shadows it casts and picking in the Scene view. A shader of a few lines works
with all of it.

## Making one

In the Project panel, **Create > Shader** makes a commented template. Double-click it to edit
it in your code editor. Select a material and pick it in **Shader**: its properties show in the
material's Inspector, under the entity and in the material asset.

```wgsl
// Stripes that scroll, glow at their edges and have holes between them.
shader "Custom/Stripes" {
    lighting: lit,
    surface: cutout,
}

properties {
    /// The stripes' colour.
    color: Color = (0.2, 0.6, 1, 1),
    /// How many stripes across the surface.
    count: Range(1, 20) = 6,
    edge: Color(hdr) = (3, 1, 0.2, 1),
    speed: Float = 0.5,
    holes: Toggle = true,
    pattern: Enum(Stripes, Checks) = Stripes,
    noise: Texture2D = gray,
}

fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    var t = fract(in.uv.x * props.count + in.time * props.speed);
    if (props.pattern == PATTERN_CHECKS) {
        t = fract(t + floor(in.uv.y * props.count) * 0.5);
    }
    s.albedo = props.color.rgb * sample(noise, in.uv).r * 2.0;
    s.smoothness = 0.8;
    if (t > 0.85) {
        s.emission = props.edge.rgb;
    }
    if (props.holes != 0u && t < 0.25) {
        s.alpha = 0.0;
    }
    return s;
}
```

## The header

```wgsl
shader "Custom/Name" {
    lighting: lit,      // lit or unlit
    surface: opaque,    // opaque, cutout, transparent, fade or additive
    bounds: 0.5,        // meters its vertex function may move things (optional)
}
```

- **lighting**: `lit` surfaces take every light; `unlit` ones show their albedo plus their
  emission as they are (no light, no shadows on them; they still cast shadows).
- **surface**: what a material starts as when it picks the shader. Each material can change
  it (and its alpha cutoff, and double-sidedness) in its Inspector. **Cutout** surfaces are
  holes where `alpha` is below the cutoff, in their shadows too.
- **bounds**: for shaders that move vertices, how far (meters). Objects are culled by their
  bounds widened by it, so a mesh bent past its own bounds isn't left out while part of it
  shows.

## Properties

Each property is a name (a WGSL identifier), a type and, optionally, a default. A `///`
comment above it is its tooltip in the Inspector, where it's labelled from its name
(`edge_width` → *Edge Width*).

| Type | In the Inspector | In the shader |
|---|---|---|
| `Float = 1.5` | a number | `props.name: f32` |
| `Range(0, 1) = 0.5` | a slider (values kept within; the lowest first) | `props.name: f32` |
| `Int = 3` | a whole number | `props.name: i32` |
| `Toggle = true` | a checkbox | `props.name: u32`, 1 or 0: test with `props.name != 0u` |
| `Enum(Calm, Storm) = Calm` | a drop-down | `props.name: u32`, compared with the constants `NAME_CALM`, `NAME_STORM` |
| `Color = (r, g, b, a)` | a colour picker (sRGB) | `props.name: vec4<f32>`, in linear light |
| `Color(hdr) = (4, 1, 0, 1)` | a colour and an intensity | `props.name: vec4<f32>`, linear, brighter than 1 allowed (it glows with bloom) |
| `Vector = (x, y, z, w)` | four numbers | `props.name: vec4<f32>` |
| `Texture2D = white` | a texture picker | a texture named `name`: `sample(name, uv)` |

Some names tell what can't run the shader's code what a surface is: rays traced through
the scene (the [path traced view](rendering.md#debug-views), realtime global illumination,
lightmap bakes) and impostor captures. Its colour is `base_color` (else its first colour)
times `base_map` (else its first texture white by default). A cut-out one's outline is the
red of `alpha_map` or `opacity_map`, white where it shows, if it has one (a picture's outline
kept as a picture of its own, as in a JPEG's): else that texture's alpha.

### Static properties

`static` before a toggle, an enum or a whole number makes it a **pipeline constant** (a WGSL
`override`) rather than a uniform:

```wgsl
properties {
    foam: static Toggle = true,
    quality: static Enum(Low, High) = High,
}

fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    if (foam) { ... }                  // the name itself, a bool
    if (quality == QUALITY_HIGH) { ... }
    return s;
}
```

Each combination of values is its own **variant**, compiled with the value fixed: the GPU
drops the branches it doesn't take, so an expensive feature costs nothing where it's off.
Materials with the same values share their variant. Use it for features a material turns on
or off; use ordinary properties for values that change often (each variant is compiled the
first time it's drawn).

A texture's default (`white`, `black`, `gray` or `normal`: a flat normal map) is what it
samples when the material sets none. A shader has at most **5 textures**. Each is sampled as
its own import settings say (filter, wrap, anisotropy): a clamped mask beside repeating
pictures works as it should. A texture passed to a function of your own (a
`texture_2d<f32>` parameter) is sampled by `sample()` with the first texture's settings; to
keep its own, pass its sampler with it, named after it (`grass_sampler`), and sample with
WGSL's `textureSample`:

```wgsl
fn tiled(t: texture_2d<f32>, s: sampler, uv: vec2<f32>) -> vec4<f32> {
    return textureSample(t, s, uv * 8.0);
}
// …
let g = tiled(grass, grass_sampler, in.uv);
```

Materials keep only the values they set; the rest follow the shader's defaults. Switching a
material to another shader keeps the values of properties with the same name and type.

### Standard's switches

Every lit surface shader, shader graphs included, has Standard's two switches in its
materials: **Specular Highlights** (the lights' shiny spots) and **Reflections** (the
environment's). The engine reads them; they aren't in `props`. Where the shader lights itself,
`standard_light()` and `standard_ambient()` follow them too. A shader can declare either one
itself (`specular_highlights: Toggle = false`) to change its default or read it in its code.

## The vertex function

A shader can also move its mesh's vertices (wind in grass, waves, wobbling jelly) with an
optional vertex function:

```wgsl
fn vertex(in: VertexInput) -> Vertex {
    var v = vertex_of(in);     // the vertex as it is
    let sway = sin(in.time * 2.0 + in.world.x) * props.strength;
    v.position.x = v.position.x + sway * in.position.y;
    return v;
}
```

| `in` | What it is |
|---|---|
| `position`, `normal`, `tangent`, `uv`, `uv1`, `color` | The mesh's vertex, in object space. |
| `world` | Where the vertex is in the world, before it moves (to vary along the scene). |
| `time` | Seconds of game time. |
| `eye` | Where the camera looks from, in object space: what a billboard turns to face. For an orthographic camera, far back along its view. In shadow passes, the light (far back towards a directional one): a billboard turned to it casts the shadow of its side facing the light. |
| `shadow` | `true` while it's drawn into a shadow map (to cast a shadow shaped otherwise, or none: move it away). |
| `origin` | The object's pivot in the world: to vary things object by object (each plant its own phase). |
| `to_object` | From the world to the object's space: `(in.to_object * vec4<f32>(dir, 0.0)).xyz` turns a world direction (wind, gravity) into the vertex's. |
| `wind` | The scene's [wind](#wind) where the object stands: `xyz` its direction × strength (world space, 1 a fresh breeze), `w` how gusty it is. Zero without wind zones. |

It returns a `Vertex`: `position`, `normal` and `tangent` (w: the bitangent's sign), in object
space. Turning a surface means turning its tangent too, so normal maps stay right. It runs in every pass (what's
drawn, its depth, its shadows, picking), so the mesh and its shadow move together. Set the
header's `bounds` to how far it moves things.

## The surface function

```wgsl
fn surface(in: SurfaceInput) -> Surface
```

What it's given, in `in`:

| Field | What it is |
|---|---|
| `world` | The point, in world space. |
| `normal` | The mesh's normal there (world space, unit length), facing the side being drawn. |
| `tangent` | The mesh's tangent (world space); `w` is the bitangent's sign. |
| `uv` | Texture coordinates, with the material's tiling and offset. |
| `uv1` | The mesh's second texture coordinates, as they are (its first set if it has one). |
| `color` | The mesh's vertex colour, linear (white if it has none). Standard multiplies it into the base colour (unless its material's **Vertex Colors** is off); your shader decides what it means. |
| `view_dir` | Unit vector from the point towards the camera. |
| `screen` | The pixel being drawn. |
| `time` | Seconds of game time (in the editor, since the view started drawing). |
| `tint` | The Mesh Renderer's colour (linear). The engine multiplies it in for you. |
| `eye` | Where the camera looks from, in the object's own space (as the vertex function has it). |
| `local` | The point in the object's own space. |
| `origin`, `to_object` | The object's pivot in the world, and from the world to its space (as the vertex function has them). |
| `screen_uv` | The pixel, from 0 to 1 across the screen (for `scene_color`). |
| `depth` | How far the point is from the camera, in meters along the view (as `scene_depth`). |

What it returns, a `Surface` (start from `default_surface()`):

| Field | Default | What it is |
|---|---|---|
| `albedo` | white | Base colour, linear. |
| `alpha` | 1 | Opacity: holes in cutout surfaces, blending in transparent and fade ones. |
| `normal` | (0, 0, 1) | The normal in tangent space: (0, 0, 1) is the mesh's own. |
| `metallic` | 0 | 0 dielectric, 1 metal. |
| `smoothness` | 0.5 | 0 rough, 1 mirror-like. |
| `occlusion` | 1 | How much ambient light reaches it (times the screen-space ambient occlusion). |
| `emission` | black | Light it gives off, linear (above 1 glows with bloom). |
| `subsurface` | (0, 0, 0, 0) | Light that goes in under it (skin, wax, leaves): rgb the colour it takes there (linear), w how far it spreads, 0 to 1 (0: none). Such a surface is lit as Standard's [Subsurface](materials-and-textures.md#subsurface) is, not by the shader's `light()`. |
| `thickness` | 1 | With `subsurface`: how much light it stops coming through from behind, 0 (a leaf) to 1 (none). |

Helpers:

- `sample(texture, uv) -> vec4<f32>`: a texture property at `uv`.
- `sample_level(texture, uv, level) -> vec4<f32>`: at a mip level, which works anywhere (in
  `light()`, in loops and branches) where `sample` can't.
- `tangent_to_world(normal, in.normal, in.tangent)`: a tangent-space normal in world space.
- `unpack_normal(texel) -> vec3<f32>`: a normal map's texel as a tangent-space normal, for
  `s.normal` (from its red and green: two-channel maps, as normal maps are compressed, too).
- WGSL's own functions: `mix`, `smoothstep`, `saturate` (numbers and vectors), `fract`,
  `sin`, `dot`, `normalize`…
- `PI` and `luminance(colour) -> f32` are there already: a shader that defines its own
  fails as a redefinition.

The same function also runs for the shadows a surface casts and for picking: there only its
`alpha` matters, and `in` has the point, the UVs and the time (not the view: `view_dir` and
`screen` mean nothing there). Use what `in` gives rather than the engine's own variables, which
aren't there in every pass.

## Lighting it yourself

A lit shader can also decide how light falls on it (toon bands, light through leaves, hatching,
fake subsurface), with two optional functions. Without them it's lit as Standard is.

```wgsl
// Each light reaching the point: its share of the colour.
fn light(in: LightInput) -> vec3<f32> {
    let lit = step(0.0, dot(in.normal, in.direction)) * in.shadow;   // lit or not
    return in.albedo * in.color * lit;
}

// The light from the surroundings (sky, ambient colour, reflections).
fn ambient(in: AmbientInput) -> vec3<f32> {
    return in.albedo * in.diffuse * in.occlusion;
}
```

`light()` runs for every light reaching the point (directional ones, and the point and spot
lights of its cluster) and the results add up; `ambient()` once, and replaces the light from
the surroundings and the reflections (screen-space ones included). Emission and fog are added
after them, as always.

| `LightInput` | What it is |
|---|---|
| `direction` | Unit vector from the point towards the light. |
| `color` | The light's colour times its intensity, with its falloff (linear). |
| `shadow` | 1 lit, 0 in the light's shadow, soft in between (contact shadows included). |
| `kind` | 0 directional, 1 point, 2 spot, 3 rectangle, 4 disc, 5 tube, 6 pyramid, 7 box (an area light's `direction` points at the middle of its light on the point). |
| `normal`, `view_dir`, `world` | The surface's world normal (as `surface()` bent it), the way to the camera, the point. |
| `tangent`, `bitangent` | Along the surface, square to `normal`: along its texture's U and V (world). Light along a grain (brushed metal, satin) needs them. |
| `albedo`, `metallic`, `smoothness` | What `surface()` returned. |
| `uv`, `screen` | The texture coordinates and the pixel. |

| `AmbientInput` | What it is |
|---|---|
| `normal`, `view_dir`, `world`, `tangent`, `bitangent`, `albedo`, `metallic`, `smoothness`, `uv`, `screen` | As in `LightInput`. |
| `occlusion` | The surface's ambient occlusion times the screen-space one. |
| `diffuse` | The sky's (or the ambient colour's) light on the normal, linear. |
| `reflection` | The surroundings seen along the reflection (sky, reflection probes), blurred as rough as the surface is. |

To change only part of Standard's lighting, call it: `standard_light(in)` and
`standard_ambient(in)` give what Standard would. Read textures in `light()` with
`sample_level` (a ramp: `sample_level(ramp, vec2<f32>(t, 0.5), 0.0)`). The built-in
**Toon** and **Vegetation** shaders are examples to start from.

## What's behind

A transparent surface can read the opaque scene behind it: its colour and how far it is. That
is refraction, heat haze, frosted glass, and water that's clear in the shallows and dark in
the depths.

```wgsl
shader "Custom/Water" {
    lighting: lit,
    surface: transparent,
}

fn surface(in: SurfaceInput) -> Surface {
    // How much water there is between the surface and the bottom.
    let water = scene_depth(in.screen_uv) - in.depth;
    // What's under it, bent a little by the waves.
    let wobble = vec2<f32>(sin(in.world.x * 3.0 + in.time), cos(in.world.z * 3.0 + in.time)) * 0.004;
    let under = scene_color(in.screen_uv + wobble);
    var s = default_surface();
    s.albedo = mix(under, vec3<f32>(0.02, 0.12, 0.15), saturate(water / 4.0));
    s.smoothness = 0.95;
    return s;
}
```

- `scene_color(uv) -> vec3<f32>`: the opaque scene (sky and decals included) at `uv`, from 0 to
  1 across the screen (`in.screen_uv`), linear and HDR.
- `scene_depth(uv) -> f32`: how far it is from the camera there, in meters along the view (as
  `in.depth`).

The engine copies the scene for them only in frames where a transparent surface whose shader
uses them is drawn. Opaque surfaces get last frame's copy, and other transparent surfaces
aren't in it.

## The built-in shaders

Besides Standard and Unlit, the engine has shaders written as a project's are: pick them in a
material's **Shader**. **Copy to Project** (under it) copies one into a `.ushader` beside the
material, to change it; the material uses the copy.

| Shader | What it's for |
|---|---|
| **Vegetation** | Trees, bushes, grass. They sway in the wind (more the higher they are, gusts moving across the scene, the leaves fluttering): the scene's [wind zones](#wind) where they blow (unless *wind zones* is off), their own *wind direction* where none do. Each plant is a little different by where it stands, darker at the foot (*bottom* and *top colour* up to *height*), and light comes through the leaves from behind (*translucency*, tinted by the *subsurface map*). Tree generators' *extra map* gives smoothness (red), metallic (green) and occlusion (blue). Use it on trunks and leaves alike so they sway together. Cutout and two-sided by default. |
| **Triplanar** | Textures projected from the three axes and blended by which way the surface faces: rocks, cliffs and blockouts need no texture coordinates. In *World* space the texture keeps its size however the object is scaled; in *Object* space it moves with it. *Scale* is the meters a repeat covers; *sharpness* how narrow the blends are. Normal maps too. |
| **Terrain** | Up to four layers (grass, earth, rock, sand) painted by the red, green, blue and alpha of a *splat map*, or of the mesh's vertex colours. Each layer has a picture, a colour, a tiling and a smoothness; where the pictures have height in their alpha, *height blend* makes the borders meet like real ground. Nothing painted: the first layer. |
| **Toon** | Cel shading: light in flat bands (*bands*, *softness*) or along a *ramp* picture, crisp shadows, a sharp highlight, a rim of light on the edges and a dark line where the surface turns away (*outline*, on rounded shapes). Shadows take the *shadow colour*. It lights itself with every light, shadow and the sky the scene has. |
| **Matcap** | Lighting painted in a picture: a sphere lit (or drawn) as wanted, and each point takes the colour of the sphere where its normal faces the camera. No lights or shadows: very cheap, any look a sphere can have (clay, chrome, toon). Unlit. |
| **Impostor** | What the [Impostor Generator](rendering.md#impostors) makes: a card facing the camera that shows a model's captured views. |

### Wind

A **Wind Zone** (*Create > Effects > Wind Zone*, or **Add Component > Rendering**) blows through the scene:
plants with the Vegetation shader lean and flutter in it, and any shader's vertex function reads
it where its object stands (`in.wind`). The zones reaching a place add up.

| Field | What it does |
|---|---|
| *Mode* | **Directional**: everywhere, along the entity's forward (its blue arrow). **Spherical**: out from the entity, fading to nothing at its *radius*. |
| *Main* | How hard it blows (1 a fresh breeze). |
| *Turbulence* | How gusty it is: how much plants shake round the way it pushes them. |
| *Pulse magnitude*, *frequency* | How much its strength swells and drops (0 to 1 of it), and how many times a second. |

## Post-processing shaders

A shader with `stage: post` changes a camera's whole image instead of a surface: outlines,
distortions, colour looks, scanlines. It runs after lighting, depth of field and motion blur,
in HDR (before bloom, exposure and tonemapping, which still apply to its result).

```wgsl
shader "Custom/Depth Tint" {
    stage: post,
}

properties {
    tint: Color = (1, 0.8, 0.6, 1),
    reach: Float = 30,
}

fn post(in: PostInput) -> vec4<f32> {
    let far = saturate(in.depth / props.reach);
    return vec4<f32>(mix(in.color.rgb, props.tint.rgb, far), in.color.a);
}
```

| `in` | What it is |
|---|---|
| `uv` | Where on the image (0..1 from the top left). |
| `color` | The image there, linear and HDR (above 1 where things glow). |
| `depth` | How far the surface there is from the camera, in meters (the far plane for the sky). |
| `time` | Seconds of game time. |
| `size` | The image's size in pixels (one pixel across is `1.0 / in.size.x`). |

`scene(uv)` reads the image anywhere (blurs, distortions) and `scene_depth(uv)` its depth
(outlines where it jumps). Properties work as in surface shaders, `static` ones too.

To use one, make a material with it and add the material to a **post-processing profile**,
under **Custom Effects** (**Add Effect**): effects apply in their order, each at its
**Intensity** (0: the image as it was, 1: the effect's). Volumes blend them like any other
effect: a local volume's effect fades in as the camera goes in. **Create > Post-processing
Shader** makes a commented template (a vignette).

## Errors and editing

When a shader is saved, the editor reads it again: the Console says it compiles, or where it
doesn't (`Shaders/Stripes.ushader:21: …`; double-click the message to open the file at that
line). Materials using it change at once, in Play mode too. While it doesn't compile, its
materials draw **magenta**. Selecting a shader shows its properties and whether it compiles.

A build checks every shader the game uses and stops on the first that doesn't compile, saying
where. Built games carry their shaders' source; the player compiles them when it loads them.

## Shader graphs

A **shader graph** (`.ushadergraph`) makes a shader from nodes, without writing WGSL:
**Create > Shader Graph > Empty** (or **Post-processing Shader Graph**), then double-click
it. Materials pick it like any shader; builds carry the shader it makes.

**Create > Shader Graph > From Standard** (or **From Unlit**) makes a graph that is the
built-in shader, node by node, to change from there: Base Color times Base Map and the
vertex colour; Metallic, Smoothness and Occlusion through the Mask Map (its red, alpha and
green); the Normal Map scaled by Normal Scale; Emission times Emission Intensity and the
Emission Map. Its properties are named as the built-in shader's, so a material switched to
it keeps its values and looks the same, *Specular Highlights* and *Reflections* included
(every lit shader has them). A built-in shader stays faster than its graph:
all its materials share one pipeline, where each graph is a shader of its own.

In the graph window:

- **Right-click** the canvas to add a node: inputs (UV, Time, World Position, Normal, View
  Direction; Scene Color and Scene Depth in post-processing graphs), values (numbers, colours,
  vectors and **properties**, which materials set), maths (Add, Multiply, Lerp, Sin, Power,
  Step, Smoothstep, Clamp, Remap, Modulo, Atan2…), vectors (Dot, Length, Normalize, Split,
  Combine, Fresnel, Distance, Cross, Reflect), logic (**Compare**, picking >, <, ==… in its
  settings, and **Branch**, which picks True or False where its Predicate is over 0.5), UV
  (Tiling And Offset, Rotate UV, Polar Coordinates), noise (**Value Noise**, **Gradient
  Noise**, **Voronoi** with its cells' distance and a number per cell) and **Custom
  Function**.
- **Drag** from an output (right) to an input (left) to link them; drag a linked input away
  to unlink it. An input with nothing linked shows its value: drag it to change it.
- Drag a node's title to move it, click it to select it (its settings, such as a property's
  name and default, show on the left) and press **Delete** to remove it. Drag the empty canvas
  to pan; scroll to zoom.
- The **Surface** node (or **Image**, for post-processing) is the result: Albedo, Alpha,
  Normal (tangent space), Metallic, Smoothness, Occlusion, Emission, and **Vertex Offset**.

**Vertex Offset** moves the mesh's vertices (in its own space): wind in grass, waves, a
flag. What's linked into it runs per vertex, in the [vertex function](#the-vertex-function):
UV, Time, World Position (before it moves), Normal, Vertex Color, properties and textures
(read at their largest mip level) work there; View Direction, Fresnel and the scene's image
don't. Set the graph's **Bounds** (the left panel) to how far it moves things, so objects
aren't culled while part of them still shows.

A **Custom Function** node runs WGSL of its own, for what no node does: its settings take an
expression of its four inputs `a`, `b`, `c` and `d` (each a `vec4<f32>`), such as
`vec4<f32>(a.xyz * b.x, 1.0)`, or a function's body that returns one (several lines, with
`let`s and a `return`). It can call anything a surface function can.

Every link carries four numbers: a node that makes one number makes it in all four, so a
number can scale a colour. The left panel names the shader, sets its stage, lighting and
surface, says whether it compiles and can show the shader it makes. Changes are saved when
the mouse is released, and the materials using it change at once.
