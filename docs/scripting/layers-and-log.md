# Layers, Log and helpers

## Layers

Layers (0 to 31) group entities for cameras and physics. Their names are set in Project
Settings > Tags and Layers.

| Function | Returns |
|---|---|
| `Layers.name(index)` | Layer `index`'s name, or `nil` if it has none. |
| `Layers.index(name)` | The layer called `name`, or `nil`. |
| `Layers.mask(...names)` | A mask with the named layers' bits set: for physics queries and camera culling masks. A name that's no layer is left out (the log warns about it, once). |

```lua
-- Rays that only see the ground and walls.
local mask = Layers.mask("Default", "Walls")
local hit = Physics.raycast(origin, direction, 50, mask)

-- Everything but one layer.
local all_but_water = bit32.band(0xFFFFFFFF, bit32.bnot(Layers.mask("Water")))

-- A camera that only draws the UI layer.
self.entity:get_component("Camera").culling_mask = Layers.mask("UI")

-- Put an entity on a layer by name.
self.entity.layer = Layers.index("Enemies") or 0
```

## Log

Messages for the Console (in the editor) or the standard output (in built games). Values are
turned into text and separated by two spaces.

| Function | |
|---|---|
| `Log.info(...)` | Information. |
| `Log.warn(...)` | Something looks wrong but the game goes on. |
| `Log.error(...)` | Something went wrong. With *Error Pause* on, the editor pauses the game. |
| `print(...)` | The same as `Log.info`. |

```lua
Log.info("spawned", enemy.name, "at", enemy.transform.position)
Log.warn("no target set on", self.entity.name)
```

## Debug

Lines to see what a script computes (where a ray goes, a range, a path), drawn over the
editor's Scene view (with its gizmos) and Game view (with its **Gizmos** button) while
playing. Built games don't draw them. Each lasts the frame it's drawn in, or `duration`
seconds; `color` is white unless given.

| Function | Draws |
|---|---|
| `Debug.draw_line(from, to, color?, duration?)` | A line between two points. |
| `Debug.draw_ray(origin, direction, color?, duration?)` | From `origin` to `origin + direction`. |
| `Debug.draw_sphere(center, radius, color?, duration?)` | Three circles around it. |
| `Debug.draw_box(center, size, rotation?, color?, duration?)` | Its edges (`rotation`: Euler angles or a `Quat`). |
| `Debug.draw_capsule(point1, point2, radius, color?, duration?)` | The centres of its two ends, and its radius. |

```lua
local hit = Physics.raycast(eye, forward, 50)
Debug.draw_ray(eye, forward * (if hit then hit.distance else 50), if hit then vector.create(1, 0, 0) else vector.create(0, 1, 0))
```

## Waiting

`wait(seconds)` and `wait_frames(n)` pause a coroutine; see
[Coroutines](game-script.md#coroutines).

## Colours

Colours are `vector`s with red, green and blue from 0 to 1 (sRGB, as colour pickers give
them). `Color(r, g, b)` makes one (and declares a colour field when used as a field's value).
Made at run time, it works as the vector it holds: `Color(1, 1, 1) * 0.5`, `a + (b - a) * t`,
`c.r` (or `c.x`) give vectors and numbers. Comparing one with a `vector` with `==` is always
false (Luau never compares a table with a vector); compare their parts, or use `vector.create`:

```lua
local Lamp = GameScript()
Lamp.tint = Color(1, 0.8, 0.5)          -- a colour field in the Inspector

function Lamp:start()
    self.entity:get_component("Light").color = self.tint
end

return Lamp
```
