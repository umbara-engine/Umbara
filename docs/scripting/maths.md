# Maths

Luau's own `math` and `vector` libraries are there (`math.clamp`, `math.lerp`, `math.noise`,
`vector.magnitude`, `vector.normalize`, `vector.lerp`…), and [`Quat`](entity-and-transform.md#quat)
for rotations. On top of them, the engine adds what games keep needing. Angles are degrees.
They give the same results on every platform.

## Maths

Where a function says *number or vector*, both arguments are of the same kind and so is the
result.

| Function | What it gives |
|---|---|
| `Maths.move_towards(current, target, max_delta)` | `current` moved towards `target` by at most `max_delta`, never past it. Numbers or vectors. |
| `Maths.move_towards_angle(current, target, max_delta)` | The same for angles, turning the short way round. |
| `Maths.lerp_angle(a, b, t)` | From `a` to `b` as `t` goes 0 to 1, the short way round. |
| `Maths.delta_angle(a, b)` | The shortest turn from `a` to `b`, -180 to 180. |
| `Maths.inverse_lerp(a, b, value)` | Where `value` is between `a` and `b`, 0 to 1. |
| `Maths.ping_pong(t, length)` | `t` going back and forth between 0 and `length`. |
| `Maths.wrap(t, length)` | `t` wrapped into 0 to `length` (also for negative `t`). |
| `Maths.smooth_step(a, b, t)` | From `a` to `b`, easing in and out. |
| `Maths.approximately(a, b, epsilon?)` | Whether two numbers are equal but for rounding. |
| `Maths.smooth_damp(current, target, velocity, smooth_time, max_speed?, dt?)` | Eases towards `target` like a damped spring, reaching it in about `smooth_time` seconds: the new value **and** the new velocity, to pass back the next time. Numbers or vectors. `dt` is the frame's unless given. |
| `Maths.smooth_damp_angle(...)` | The same for angles. |
| `Maths.project(v, on)` | `v`'s part along `on`. |
| `Maths.project_on_plane(v, normal)` | `v` with its part along `normal` taken out (sliding along a wall). |
| `Maths.reflect(v, normal)` | `v` bounced off a surface. |
| `Maths.angle(a, b)` / `Maths.signed_angle(a, b, axis)` | The angle between two directions; signed, positive turning anticlockwise about `axis`. |
| `Maths.clamp_magnitude(v, max)` | `v`, no longer than `max`. |
| `Maths.distance(a, b)` | Between two points. |
| `Maths.slerp(a, b, t)` | Turned from direction `a` towards `b`, its length blended too. |

```lua
-- A camera that follows smoothly.
function Follow:post_update(dt: number)
    local goal = self.target.transform.world_position + self.offset
    self.transform.world_position, self._velocity =
        Maths.smooth_damp(self.transform.world_position, goal, self._velocity, 0.25)
end
```

### Colours

Colours are vectors (red, green and blue, 0 to 1, as `Color()` fields hold them).

| Function | |
|---|---|
| `Maths.hsv(h, s, v)` | A colour from hue, saturation and value (each 0 to 1). |
| `Maths.to_hsv(color)` | Its hue, saturation and value. |
| `Maths.hex("#ff8800")` | A colour from `#rrggbb` (or `#rgb`). |
| `Maths.to_hex(color)` | `"#rrggbb"`. |

Blend two colours with `vector.lerp(a, b, t)`.

## Random

The game's generator, called with a dot: `Random.range(1, 2)`. `Random.new(seed?)` makes a
generator of its own, with the same functions: the same seed gives the same numbers, on every
platform (levels generated from a seed, replays).

| Function | |
|---|---|
| `value()` | 0 to 1 (1 never). |
| `range(min, max)` | A number between them. |
| `integer(min, max)` | A whole number, both included: `integer(1, 6)` is a die. |
| `chance(p)` | `true` `p` of the time (0 to 1). |
| `on_unit_sphere()` / `inside_unit_sphere()` | A direction; a point inside the unit sphere. |
| `inside_unit_circle()` | x and y inside the unit circle (z is 0). |
| `rotation()` | A [`Quat`](entity-and-transform.md#quat), any way round. |
| `color()` | Any colour. |
| `pick(list)` | One of its items (`nil` if empty). |
| `shuffle(list)` | The list, its items mixed (in place). |
| `seed(n)` | Starts the generator again from `n`. |

```lua
local loot = Random.new(level_number)
local item = loot.pick({ "sword", "shield", "potion" })
```

## Plane

A flat surface without end. `Plane.new(normal, point?)`, `Plane.from_points(a, b, c)`.

| | |
|---|---|
| `normal`, `distance` | Its normal, and its distance from the origin along it. |
| `plane:distance_to(point)` | Signed: positive on the side the normal points to. |
| `plane:side(point)` | `true` on that side. |
| `plane:closest_point(point)` | The point straight below `point` on it. |
| `plane:raycast(origin, direction)` | How far along the ray it is met, or `nil`. |
| `plane:flipped()` | Facing the other way. |

```lua
-- Where the pointer is on the ground, whether or not there's a collider there.
local origin, dir = Camera.screen_to_ray(Input.mouse_position())
local d = Plane.new(vector.create(0, 1, 0)):raycast(origin, dir)
if d then
    marker.transform.world_position = origin + dir * d
end
```

## Bounds

A box lined up with the world's axes. `Bounds.new(center, size?)`,
`Bounds.from_min_max(min, max)`, `Bounds.around(points)`. Bounds don't change: the functions
that grow one give a new one.

| | |
|---|---|
| `min`, `max`, `center`, `size`, `extents` | Its corners, middle, size and half size. |
| `b:contains(point)` / `b:intersects(other)` | |
| `b:encapsulate(point or bounds)` | A box holding it too. |
| `b:expand(amount)` | Bigger by `amount` (a number, or a vector per axis). |
| `b:closest_point(point)` / `b:distance(point)` | 0 inside. |
| `b:raycast(origin, direction)` | Where the ray enters it (0 from inside), or `nil`. |
