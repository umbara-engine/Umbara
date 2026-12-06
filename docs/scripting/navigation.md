# Navigation

Sending [Nav Agents](../concepts/navigation.md#nav-agent) somewhere, and asking the scene's
navmesh about its ground. The navmesh is baked in the editor (*Window > Navigation*); without
one, agents stand still and `Navigation`'s functions give `nil`.

## NavAgent

`self.agent` (or `entity.agent`, `get_component("NavAgent")`) is the entity's Nav Agent. Its
settings are there too: `speed`, `acceleration`, `angular_speed`, `stopping_distance`,
`radius`, `height`, `avoidance`, `update_rotation`, `base_offset`, `enabled`.

| Property | Type | |
|---|---|---|
| `destination` | `vector?` | Where it's going. Set it to send it there (taken to the nearest point of the navmesh); `nil` stops it where it is. |
| `arrived` | `boolean` | It has no destination, or it's there (within its stopping distance), or as near as it can get. |
| `reachable` | `boolean` | Its destination can be walked to. When it can't, it goes as near as it can and `arrived` turns true there. |
| `velocity` | `vector` | How it's moving now. |
| `desired_velocity` | `vector` | How it wants to move, before steering round others. |
| `remaining_distance` | `number` | How far it still has to walk. |
| `path` | `{ vector }` | The corners ahead of it on the way there, from where it is. |
| `on_navmesh` | `boolean` | It's on the navmesh (not standing off it). |
| `on_link` | `boolean` | It's crossing a [Nav Link](../concepts/navigation.md#nav-link). |
| `link_progress` | `number` | How far across (0 to 1). |

| Method | |
|---|---|
| `stop()` | Stops where it is: its destination `nil`. |
| `warp(position)` | Puts it somewhere else at once (a respawn, a teleporter): its way worked out again from there. |

Setting the destination every frame is cheap: as it moves, the end of the way the agent is
following is moved after it along the ground, and the whole way is only worked out again
about once a second (or when the destination jumps somewhere else). An enemy that chases
the player:

```lua
--!strict
local Chaser = GameScript()
Chaser.target = Entity
Chaser.catch_distance = 1.2

function Chaser:update(dt: number)
    local target = self.target :: Entity
    local p = target.transform.world_position
    self.agent.destination = p
    if vector.magnitude(p - self.transform.world_position) < self.catch_distance then
        print("caught!")
        self.agent:stop()
    end
end

return Chaser
```

A guard that walks round its waypoints (the children of an entity), waiting a moment at
each:

```lua
--!strict
local Patrol = GameScript()
Patrol.route = Entity
Patrol.wait = 1.5

function Patrol:start()
    self._points = {}
    for _, child in (self.route :: Entity).children do
        table.insert(self._points, child.transform.world_position)
    end
    self._next = 1
    self._waited = 0
    self.agent.destination = self._points[1]
end

function Patrol:update(dt: number)
    if #self._points == 0 or not self.agent.arrived then
        return
    end
    self._waited += dt
    if self._waited >= self.wait then
        self._waited = 0
        self._next = self._next % #self._points + 1
        self.agent.destination = self._points[self._next]
    end
end

return Patrol
```

### Crossing links

As an agent steps onto a Nav Link its scripts' `on_nav_link_start(link)` is called, and
`on_nav_link_end(link)` as it steps off; `link` is the link's entity. The agent follows an
arc from one end to the other while `on_link` is true: play a jump or a climb then.

```lua
local Jumper = GameScript()

function Jumper:on_nav_link_start(link: Entity)
    self.entity.animator:set_trigger("Jump")
end

function Jumper:on_nav_link_end(link: Entity)
    self.entity.animator:set_trigger("Land")
end

return Jumper
```

## Navigation

Questions about the navmesh, for anything (not only agents): where a point can be walked to,
whether there's a clear way, somewhere to wander. Positions are in the world.

### Navigation.is_ready

```lua
Navigation.is_ready(): boolean
```

Whether the scene has a navmesh, loaded.

### Navigation.path

```lua
Navigation.path(from: vector, to: vector): ({ vector }?, boolean?)
```

The corners of the shortest walk from `from` to `to` (both taken to the nearest point of the
navmesh), and whether it gets there: `false` when `to` can't be reached, and the path goes as
near as it can. `nil` if either point is nowhere near the navmesh. Its length, for choosing
the nearest of several cover points by walking distance rather than straight-line distance:

```lua
local function walk_length(from: vector, to: vector): number
    local path, complete = Navigation.path(from, to)
    if not path or not complete then
        return math.huge
    end
    local total = 0
    for i = 2, #path do
        total += vector.magnitude(path[i] - path[i - 1])
    end
    return total
end
```

### Navigation.nearest

```lua
Navigation.nearest(point: vector, reach: number?): vector?
```

The point of the navmesh nearest `point`, looking `reach` meters round it (if not given, a
little more than an agent's height up and down, and four agent radii and a meter across), or
`nil`. Where an item dropped off a ledge can be picked up from, where to spawn an enemy
near a point.

### Navigation.raycast

```lua
Navigation.raycast(from: vector, to: vector): { position: vector, normal: vector, distance: number }?
```

Walks straight along the ground from `from` towards `to`: `nil` if the way is clear, else
where it meets the edge of the walkable ground (a wall, a drop), the edge's `normal` and how
far it got. Cheaper than a path, for "can I charge straight at the player?":

```lua
if Navigation.raycast(self.transform.world_position, player_position) == nil then
    -- nothing in the way along the ground
end
```

### Navigation.random_point

```lua
Navigation.random_point(around: vector?, radius: number?): vector?
```

A random point of the navmesh within `radius` of `around` (10 m if no radius is given) that
can be walked to from `around` (never the top of a wall beside it), or anywhere on the
navmesh if no `around` is given. Points are spread evenly over the ground's area. Wandering:

```lua
if self.agent.arrived then
    self.agent.destination = Navigation.random_point(self.transform.world_position, 8)
end
```
