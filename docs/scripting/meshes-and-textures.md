# Meshes and textures from code

Scripts can make meshes and textures while the game runs: terrain from noise, a mesh
traced from a drawing, a minimap, a paintable wall. They're drawn like any other, from the
frame after they're made or changed, and they last while the game runs (they're not saved
with the scene) — unless a script saves them into the project as a model or an image
([Saving into the project](#saving-into-the-project)), which `umbara-cli generate` does
without the editor.

## Meshes

```lua
local Ramp = GameScript()

function Ramp:start()
    local mesh = Mesh.create({
        vertices = {
            vector.create(0, 0, 0), vector.create(2, 0, 0),
            vector.create(0, 1, -4), vector.create(2, 1, -4),
        },
        -- Three corners per triangle, counter-clockwise seen from the front.
        triangles = { 1, 2, 3, 2, 4, 3 },
        uvs = { vector.create(0, 0, 0), vector.create(1, 0, 0), vector.create(0, 1, 0), vector.create(1, 1, 0) },
    })
    self.renderer.mesh = mesh
end

return Ramp
```

`Mesh.create(data)` takes:

| Field | Meaning |
|---|---|
| `vertices` | The corners, as vectors, in the entity's space. |
| `triangles` | Three vertex numbers (from 1) per triangle, counter-clockwise seen from its front. |
| `normals` | Each vertex's normal. Missing: worked out, smooth. |
| `uvs` | Each vertex's texture coordinates, in the vectors' x and y. Missing: 0. |
| `uvs2` | A second set, for a lightmap (`unwrap_lightmap` makes one). Missing: the first set. |
| `colors`, `alphas` | Each vertex's colour (`Color(...)` or a vector, sRGB) and opacity: shown by materials that use vertex colours. |

It returns the mesh: `renderer.mesh = mesh` draws it (and a Collider whose shape is *Mesh* or
*Convex Hull* takes it on the next physics step). `mesh:set(data)` replaces its vertices and
triangles (the same table), `mesh:get()` gives them back, and `mesh:destroy()` frees it.
Tangents and bounds are worked out each time it's set.

## Modelling

Besides `Mesh.create`, meshes can be made whole from a few numbers or a shape, then changed.
Each change is done to the mesh itself and gives it back, so they chain.

```lua
local Arch = GameScript()

function Arch:start()
    -- Primitives: a box with rounded edges, a cone, a ring.
    local stone = Mesh.box({ size = vector.create(1, 0.5, 1), bevel = 0.05 })
    local cone = Mesh.cylinder({ radius = 0.5, top_radius = 0, height = 1.5 })
    local ring = Mesh.torus({ radius = 2, tube = 0.2 })
    -- A half circle of stones, merged into one mesh.
    local parts = {}
    for i = 0, 8 do
        local a = i * 22.5
        local at = vector.create(math.cos(math.rad(a)) * 3, math.sin(math.rad(a)) * 3, 0)
        table.insert(parts, { mesh = stone, position = at, rotation = vector.create(0, 0, a) })
    end
    table.insert(parts, { mesh = cone, position = vector.create(0, 3.5, 0), rotation = vector.zero })
    table.insert(parts, { mesh = ring, position = vector.create(0, 0.2, 0), rotation = vector.zero })
    local arch = Mesh.merge(parts):project_uvs({ mode = "box", scale = 0.5 })
    self.renderer.mesh = arch
end

return Arch
```

| Primitive | Options (all optional) |
|---|---|
| `Mesh.box` | `size` (a number or a vector; 1), `bevel` (rounds its edges), `segments` (the rounding's steps, 2). Centred. |
| `Mesh.plane` | `size` (x and z of a vector, or a number; 10), `cells` (squares each way, 1). On y = 0, facing up. |
| `Mesh.sphere` | `radius` (0.5), `segments` (24), `rings` (12). |
| `Mesh.cylinder` | `radius` (0.5), `top_radius` (0: a cone), `height` (1), `segments` (24), `caps` (true). Standing on y = 0. |
| `Mesh.torus` | `radius` (1, to the tube's middle), `tube` (0.25), `segments` (24), `sides` (12). Round y. |

Primitives' texture coordinates go 0 to 1 across each face, as the built-in meshes'.

### Shapes made into surfaces

```lua
local Pieces = GameScript()

function Pieces:start()
    -- A star pushed back 0.3 m, its edges rounded.
    local star = {}
    for i = 0, 9 do
        local r = if i % 2 == 0 then 1 else 0.45
        local a = math.rad(90 + i * 36)
        table.insert(star, vector.create(math.cos(a) * r, math.sin(a) * r, 0))
    end
    local badge = Mesh.extrude(star, { depth = 0.3, bevel = 0.05 })
    -- A vase: its outline turned round y.
    local vase = Mesh.lathe({
        vector.create(0.3, 0, 0), vector.create(0.5, 0.4, 0),
        vector.create(0.25, 1, 0), vector.create(0.35, 1.3, 0),
    }, { segments = 32 })
    -- A road 8 m wide along a smooth curve, banked into the turn, with kerbs.
    local path = Shape.smooth({
        vector.create(0, 0, 0), vector.create(0, 0, -30), vector.create(30, 0, -60),
    }, 12)
    local banks = {}
    for i = 1, #path do
        banks[i] = -10 * math.sin(math.pi * (i - 1) / (#path - 1))
    end
    local road = Mesh.sweep({
        vector.create(-4.3, 0.15, 0), vector.create(-4, 0.15, 0), vector.create(-4, 0, 0),
        vector.create(4, 0, 0), vector.create(4, 0.15, 0), vector.create(4.3, 0.15, 0),
    }, path, { rolls = banks })
    self.renderer.mesh = Mesh.merge({ badge, { mesh = vase, position = vector.create(3, 0, 0) }, road })
end

return Pieces
```

| Function | Makes |
|---|---|
| `Mesh.extrude(shape, options?)` | A flat shape (x across, y up) pushed back along -z by `depth` (1), closed at both ends (`caps`, true), its edges rounded by `bevel` in `segments` steps. Concave shapes are fine; holes aren't. It faces out whichever way its points go. |
| `Mesh.lathe(profile, options?)` | A profile (x out from the y axis, y up) turned round y by `angle` degrees (360) in `segments` steps (24). Drawn from the bottom up, it faces out. |
| `Mesh.loft(rings, options?)` | A surface through rings of points, each with as many: ring i's points joined to ring i+1's. `closed`: each ring goes round; `loop`: the last ring joins the first; `caps`: closed rings get flat ends; `flip`: it faces the other way. |
| `Mesh.sweep(profile, path, options?)` | A profile (x right, y up) carried along a path: a road, a rail, a pipe, a loop's track. Options below. |

`Mesh.sweep`'s options: `ups` (each point's up: a loop's, towards its middle; without them the
first point's up, `up` or +Y, is carried along without twisting), `rolls` (each point's bank,
degrees clockwise looking along the path: positive sinks its right side), `scales` (each
point's size for the profile), `closed` (the profile goes round: a pipe, rather than a strip),
`loop`, `caps` and `flip`. An open profile faces to its left (one drawn from left to right
faces up); a closed one faces out.

Surfaces made from shapes count their texture coordinates in meters: u across the profile, v
along the path, so a tiling texture repeats every meter (`transform_uvs` scales them). Their
normals are smooth where faces meet at less than `smooth` degrees (60), sharp elsewhere.

`Shape` makes the outlines and paths: `Shape.circle(radius, segments?)`,
`Shape.rect(width, height)`, `Shape.rounded_rect(width, height, radius, segments?)`,
`Shape.arc(radius, from, to, segments?, centre?)` (degrees anticlockwise from +x) and
`Shape.smooth(points, steps?, loop?)`, a smooth curve through the points.

### Changing a mesh

| Method | Does |
|---|---|
| `transform(position?, rotation?, scale?)` | Moves, turns (a Quat or degrees) and scales it (a number or a vector). Mirroring turns its triangles round. |
| `recalculate_normals(angle?)` | Normals worked out again: smooth where faces meet at less than `angle` degrees (60), sharp elsewhere; 0 makes every face flat. |
| `flip()` | Faces the other way. |
| `project_uvs(options?)` | Texture coordinates laid on by a projection (below). |
| `transform_uvs(options)` | Texture coordinates scaled (`scale`), turned (`rotation`, degrees) and moved (`offset`); `set = 2`: the second set's. |
| `unwrap_lightmap()` | A second set of texture coordinates for its lightmap: its faces laid flat, none overlapping, in the square. |
| `paint(color, alpha?)` | Every vertex this colour: materials that use vertex colours show it. |
| `copy()` | Another mesh, the same. |
| `bounds()` | Its lowest and highest corner, and how many vertices and triangles it has. |

`Mesh.merge(parts)` makes one mesh of several, each a mesh or `{ mesh, position, rotation,
scale }`. Tangents (for normal maps) are worked out whenever a mesh changes.

A mesh has one material. Several materials: a renderer each, or a model of several parts
([below](#saving-into-the-project)). A Collider whose shape is *Mesh* or *Convex Hull* takes
the renderer's mesh, made by a script or not.

### Texture coordinates

`project_uvs` lays texture coordinates on a mesh, the vertices split where faces need their
own (a box's edges, the seam of a round one):

| `mode` | Lays them |
|---|---|
| `"box"` (the default) | Each face from the axis it faces most: blocks, walls, rocks. |
| `"planar"` | Along `axis` (`"y"`: from above; `"x"`, `"z"`): a floor. |
| `"cylindrical"` | Round the y axis (u once round), v up: a column. |
| `"spherical"` | Round the middle (u round, v from top to bottom). |

`scale` is the meters a tile takes (a number, or x and y of a vector; for the round ones, turns
round and meters up), `offset` moves them, `position` and `rotation` place the projector, and
`set = 2` writes the second set (a lightmap's) instead.

## Saving into the project

In the editor (playing) and from the command line, what scripts make can be saved into the
project's Assets folder, to be imported, placed in scenes and built like any model or image.
A built game has no project to save into: saving there is an error.

```lua
local Kit = GameScript()

function Kit:start()
    local deck = Mesh.box({ size = vector.create(8, 0.5, 8), bevel = 0.05 })
        :transform(vector.create(0, -0.25, 0))
        :project_uvs({ scale = 4 })
        :unwrap_lightmap()
    local rail = Mesh.sweep(Shape.circle(0.1, 8), { vector.create(-4, 0.6, 0), vector.create(-4, 0.6, -8) }, { closed = true, caps = true })
    Model.save("Models/Kit/Deck.glb", {
        { mesh = deck, name = "Deck", material = { name = "Concrete", color = Color(0.6, 0.6, 0.6), roughness = 0.9 }, collider = "mesh" },
        { mesh = rail, name = "Rail", material = { name = "Steel", color = Color(0.8, 0.8, 0.85), metallic = 1, roughness = 0.3 } },
    })
    local noise = Texture.create(64, 64)
    for y = 0, 63 do
        for x = 0, 63 do
            local v = 0.5 + 0.1 * math.noise(x / 8, y / 8)
            noise:set_pixel(x, y, Color(v, v, v))
        end
    end
    noise:save("Textures/Kit/Concrete.png")
end

return Kit
```

`Model.save(path, parts)` writes a binary glTF (`.glb`, added if the path lacks it) under
Assets/ and gives its GUID. Saved again, it keeps its GUID and import settings, so scenes that
placed it show the new one. Each part is placed as an entity of its own (with its `name`) and
takes:

| Field | Meaning |
|---|---|
| `mesh` | The mesh. |
| `name`, `position`, `rotation`, `scale` | Its entity and where it sits in the model. |
| `material` | A material of the project, by path (`"Materials/Tarmac.umat"`: the model's import settings put it in place), or the model's own: `{ name, color, alpha, metallic, roughness, emission }`. Parts with one material name share it. |
| `collider` | `"mesh"` (its triangles: what doesn't move), `"convex"` or `"box"`: the Collider placing it adds. |
| `physics_material`, `trigger` | The collider's physics material (a path) and whether it's a trigger. |
| `hidden` | Not drawn. With a `collider`, that collider alone (an invisible wall, a trigger); without one, placed switched off. |

`mesh:save(path, part?)` saves a model of that one mesh. `texture:save(path, options?)` writes
a PNG (`options.kind`: `"color"`, `"normal"` for a normal map, `"data"` for masks), its filter
and wrap as the texture's.

### Generators: `umbara-cli generate`

A generator is a script that isn't on an entity: run once from its first line, it makes a
project's models and textures from code, without the editor (an agent's or a build's way to
make art from code, again whenever it changes):

```lua
-- Source/Generate/Pillars.luau: umbara-cli generate . Source/Generate/Pillars.luau --arg count=4
local args = ...
local count = tonumber(args.count) or 3
for i = 1, count do
    local height = 2 + i
    local pillar = Mesh.cylinder({ radius = 0.4, height = height, segments = 16 })
        :project_uvs({ mode = "cylindrical", scale = vector.create(1, 2, 0) })
    Model.save(`Models/Pillars/Pillar{i}.glb`, {
        { mesh = pillar, material = "Materials/Stone.umat", collider = "convex" },
    })
    print(`pillar {i}: {height} m`)
end
```

It gets the `--arg NAME=VALUE` pairs as a table (`...`), may `require("./Helpers")` the
scripts beside it, and has ten minutes (`--timeout S`). What it prints is printed; a failure
exits 1. See [the command line](../command-line.md).

## Textures

```lua
local Minimap = GameScript()

function Minimap:start()
    self.map = Texture.create(64, 64, { filter = "point" })
    self.map:fill(Color(0.1, 0.1, 0.1))
    self.renderer:set_texture("base_map", self.map)
end

function Minimap:update()
    local p = self.transform.position
    self.map:set_pixel(math.floor(p.x) + 32, math.floor(-p.z) + 32, Color(1, 0.8, 0))
    self.map:apply()
end

return Minimap
```

`Texture.create(width, height, options?)` makes a texture of that many pixels (1 to 8192 a
side), transparent black, with `options.filter` (`"point"`: blocky, for pixel art; smooth
otherwise) and `options.wrap` (`"clamp"`; repeating otherwise).

| Method | Does |
|---|---|
| `set_pixel(x, y, color, alpha?)` | One pixel (x and y from 0, from the top left). |
| `get_pixel(x, y)` | A pixel's colour and opacity. |
| `fill(color, alpha?)` | Every pixel. |
| `set_pixels(colors, alphas?)` | Every pixel, row by row from the top left. |
| `apply()` | Shows what was drawn, from the next frame. Drawing without it changes nothing yet. |
| `destroy()` | Frees it. |

Give it to a renderer's material with `self.renderer:set_texture("base_map", texture)` (any
of its material's texture properties), or to every material with `Shader.set_global_texture`.
`apply` sends the whole texture to the GPU: draw everything a frame needs, then apply once.
