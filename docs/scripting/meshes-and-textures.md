# Meshes and textures from code

Scripts can make meshes and textures while the game runs: terrain from noise, a mesh
traced from a drawing, a minimap, a paintable wall. They're drawn like any other, from the
frame after they're made or changed, and they last while the game runs (they're not saved
with the scene).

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
| `colors`, `alphas` | Each vertex's colour (`Color(...)` or a vector, sRGB) and opacity: shown by materials that use vertex colours. |

It returns the mesh: `renderer.mesh = mesh` draws it (and a Collider whose shape is *Mesh* or
*Convex Hull* takes it on the next physics step). `mesh:set(data)` replaces its vertices and
triangles (the same table), `mesh:get()` gives them back, and `mesh:destroy()` frees it.
Tangents and bounds are worked out each time it's set.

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
