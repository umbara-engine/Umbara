# Lines and trails

A **Line Renderer** draws a ribbon through points: a laser, a rope, a path on a map, an
aiming arc. A **Trail Renderer** leaves a ribbon behind its entity as it moves, each point
fading away after a while: a sword's swing, a tracer, a comet's tail, skid marks. Both are in
**Add Component > Effects**.

The ribbon faces the camera (each camera sees it from the front), as wide as its **Width**
times its **Width Curve**, coloured by its **Color** gradient (colour and opacity). Without a
**Material** it's unlit and as see-through as its colour says; with one, it's drawn with it,
tinted by those colours, its glow too: one emissive material gives every trail the glow of its
own colours (its texture laid along the ribbon: once along it with **Stretch**, once every
width with **Tile**).

## Line Renderer

| Field | |
|---|---|
| Points | Where it goes, in order. |
| World Space | The points are where they are in the world; otherwise in the entity's space (moving and turning with it). |
| Closed | The last point joins the first. |
| Width, Width Curve | Its width along its length (0 at its start, 1 at its end). |
| Color | Its colour and opacity along its length. |
| Intensity | Its colour's brightness: above 1 it glows (with bloom), a neon line or a light trail. |
| Alignment | **View**: facing the camera; **Transform Z**: flat, facing along the entity's Z (marks on a floor). |

## Trail Renderer

| Field | |
|---|---|
| Time | Seconds a point lasts. |
| Min Vertex Distance | How far the entity moves before a point stays behind. |
| Width, Width Curve | Its width over a point's life (0 new, 1 about to go). |
| Color | Its colour and opacity over a point's life (fading out by default). |
| Intensity | Its colour's brightness: above 1 it glows (with bloom), a neon line or a light trail. |
| Emitting | Leaving points (off: what's there fades away). |
| Alignment | **View**: facing the camera; **Transform Z**: flat, facing along the entity's Z: skid marks, footprints (turn the entity so its Z points out of the ground). |

Trails leave points while the game plays (in the editor, in Play mode).

## From scripts

`self.line` and `self.trail` are the entity's Line and Trail Renderers, their fields by name
(`points` is a list of vectors; `width_curve` a [Curve](../scripting/game-script.md#fields),
`color` a Gradient).

```lua
-- A laser from the gun to what it hits.
function Gun:update(dt: number)
    local from = self.muzzle.transform.world_position
    local dir = self.transform.forward
    local hit = Physics.raycast(from, dir, 100)
    self.line.points = { from, if hit then hit.point else from + dir * 100 }
end
```

| | |
|---|---|
| `line:set_point(i, p)`, `line:get_point(i)` | One point (from 1). |
| `line.point_count` | How many. |
| `trail:clear()` | Every point gone at once (after a teleport). |
| `trail.emitting` | Leaving points or not. |
