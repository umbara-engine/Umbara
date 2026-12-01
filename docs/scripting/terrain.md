# Terrain

`Terrain` is the ground made by the scene's [terrains](../concepts/terrain.md): all of them,
side by side, as one. Positions are in the world; `x` and `z` can be anywhere over the
terrains (across their edges too), and functions give `nil` off them.

## Reading the ground

### Terrain.height_at

```lua
Terrain.height_at(x: number, z: number): number?
```

The ground's height at (`x`, `z`). Keeping something on the ground:

```lua
local p = self.transform.world_position
local y = Terrain.height_at(p.x, p.z)
if y then
    self.transform.world_position = vector.create(p.x, y, p.z)
end
```

### Terrain.normal_at

```lua
Terrain.normal_at(x: number, z: number): vector?
```

Which way the ground faces at (`x`, `z`): straight up on flat ground. Its `y` is how flat it
is (1 flat, 0 a wall): steep slopes can be too steep to walk.

### Terrain.weights_at

```lua
Terrain.weights_at(x: number, z: number): { number }?
```

The four layers' shares at (`x`, `z`), adding up to 1: what the ground is there. Footstep
sounds by what's underfoot:

```lua
local w = Terrain.weights_at(p.x, p.z)
if w and w[2] > 0.5 then
    -- mostly the second layer (rock)
end
```

### Terrain.raycast

```lua
Terrain.raycast(origin: vector, direction: vector, max_distance: number?): TerrainHit?
```

Where a ray first meets the ground: `{ entity, point, distance }` (the terrain it hit). It
only sees terrains; [`Physics.raycast`](physics.md#physicsraycast) sees them and everything
else.

## Changing the ground

Brushes change the ground while the game plays: its look, its collider and what the
functions above read. They work across the terrains' edges, as the editor's do, and say
whether they touched any terrain. What they change isn't saved to the project.

Each takes a `position` (only its `x` and `z` count), a `radius` in metres and an optional
`falloff` (0: hard edged; 1: fading from the middle; 0.5 when `nil`).

### Terrain.raise / Terrain.lower

```lua
Terrain.raise(position: vector, radius: number, amount: number, falloff: number?): boolean
Terrain.lower(position: vector, radius: number, amount: number, falloff: number?): boolean
```

Up (or down) by `amount` metres in its middle. A crater where something lands:

```lua
function Bomb:on_collision_enter(c)
    Terrain.lower(c.point, 4, 1.5, 0.8)
    self.entity:destroy()
end
```

### Terrain.flatten

```lua
Terrain.flatten(position: vector, radius: number, height: number, strength: number?, falloff: number?): boolean
```

Towards `height` (in the world) by `strength` (0 to 1; 1, all the way, when `nil`): a pad
for a building.

### Terrain.smooth

```lua
Terrain.smooth(position: vector, radius: number, strength: number?, falloff: number?): boolean
```

Towards the heights around each point, by `strength` (0.5 when `nil`).

### Terrain.noise

```lua
Terrain.noise(position: vector, radius: number, amount: number, scale: number?, falloff: number?): boolean
```

Up and down by noise: `amount` metres, its features `scale` metres across (8 when `nil`).

### Terrain.paint

```lua
Terrain.paint(position: vector, radius: number, layer: number | string, strength: number?, falloff: number?): boolean
```

A layer (its number from 1, or its name) up by `strength` (1 when `nil`), the others down.
Tracks behind a car:

```lua
function Car:update(dt)
    if self.speed > 2 then
        Terrain.paint(self.transform.world_position, 0.8, "Dirt", 0.3)
    end
end
```
